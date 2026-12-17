//! Single OpenAI-compatible chat-completions HTTP attempt
//! (`project/instrukt/adr/0002-openai-compatible-direct-http-client`).

use instrukt_core::config::LlmEndpointConfig;
use instrukt_outside::http::{
    BodyReadError, ClientConfig, Judgment, build_single_send_client, judge_reqwest_error,
    judge_response, read_bounded_body, redact_text, redact_url, send_metered,
};
use instrukt_outside::{CallKey, CallMeter, ChargeRule, Extent, Gate, Settings, Tried};
use serde::{Deserialize, Serialize};

use super::{CONNECT_TIMEOUT, CallDefect, MAX_RESPONSE_BODY_BYTES};

/// Completed response from one endpoint attempt: either a bounded text answer
/// or a post-call refusal that retires only this endpoint for the current call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AttemptCompletion {
    Answered(String),
    Refused(PostCallRefusal),
}

/// Post-call refusal produced by one endpoint attempt (causes no outside-gate
/// cooldown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PostCallRefusal {
    /// Model did not finish with `finish_reason == "stop"` (provider finish
    /// string is stripped at construction so untrusted text never leaks).
    CutOff,
    /// Endpoint rejected the request with HTTP 400, 413, or 422.
    EndpointRejected { status: u16 },
    /// `200 OK` body exceeded the size limit, was invalid UTF-8/JSON, lacked a
    /// first choice, or returned blank content.
    MalformedAnswer { detail: &'static str },
}

/// Minimal capability-free chat-completions request: `tools` is structurally
/// unrepresentable and no earlier conversation or `response_format` is sent.
#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: [UserMessage<'a>; 1],
    max_completion_tokens: u32,
}

#[derive(Serialize)]
struct UserMessage<'a> {
    role: &'static str,
    content: &'a str,
}

/// Lenient OpenAI-compatible chat-completions response envelope.
#[derive(Deserialize)]
struct ChatCompletionResponse {
    #[serde(default)]
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    finish_reason: Option<String>,
    #[serde(default)]
    message: Option<ChoiceMessage>,
}

#[derive(Deserialize)]
struct ChoiceMessage {
    #[serde(default)]
    content: Option<String>,
}

/// Prepared transport target for a single endpoint attempt.
pub(super) struct AttemptTarget<'a> {
    endpoint: &'a LlmEndpointConfig,
    request_url: String,
    safe_url: String,
    meter_key: Option<(&'a CallMeter, CallKey)>,
}

impl<'a> AttemptTarget<'a> {
    pub(super) fn prepare(
        endpoint: &'a LlmEndpointConfig,
        meter: Option<(&'a CallMeter, &str)>,
    ) -> Self {
        let request_url = completions_url(&endpoint.url);
        let safe_url = redact_url(&request_url);
        let meter_key = meter.map(|(m, caller)| {
            (
                m,
                CallKey::new(
                    "llm",
                    redact_url(endpoint.url.as_str())
                        .trim_end_matches('/')
                        .to_owned(),
                    caller,
                ),
            )
        });
        Self {
            endpoint,
            request_url,
            safe_url,
            meter_key,
        }
    }

    pub(super) async fn execute(
        &self,
        prompt: &str,
        max_tokens: u32,
        gate: &Gate,
        settings: &Settings<'_>,
    ) -> Tried<AttemptCompletion, CallDefect> {
        let client = match build_single_send_client(&ClientConfig {
            connect_timeout: CONNECT_TIMEOUT,
            request_timeout: self.endpoint.timeout,
            follow_redirects: false,
            ..ClientConfig::default()
        }) {
            Ok(client) => client,
            Err(error) => {
                return Tried::Defect(CallDefect::HttpClient(redact_text(
                    &error.without_url().to_string(),
                )));
            }
        };
        let body = ChatCompletionRequest {
            model: &self.endpoint.model,
            messages: [UserMessage {
                role: "user",
                content: prompt,
            }],
            max_completion_tokens: max_tokens,
        };
        let mut request = client.post(self.request_url.as_str()).json(&body);
        if let Some(secret) = self.endpoint.api_key.as_ref() {
            request = request.bearer_auth(secret.expose());
        }
        let send_result = match &self.meter_key {
            Some((meter, call_key)) => {
                send_metered(request, meter, call_key, ChargeRule::AllCharged).await
            }
            None => request.send().await,
        };
        let response = match send_result {
            Ok(response) => response,
            Err(error) => {
                let scrubbed = error.without_url();
                let defect = CallDefect::Transport {
                    url: self.safe_url.clone(),
                    cause: redact_text(&scrubbed.to_string()),
                };
                return match judge_reqwest_error(&scrubbed, settings) {
                    Judgment::Unavailable(unavailable) => Tried::Unavailable(unavailable, defect),
                    Judgment::Defect | Judgment::Success => Tried::Defect(defect),
                };
            }
        };
        // Stamp header receipt time and judge status/headers BEFORE reading
        // any response body (`project/instrukt/spec/domain/screening`).
        let received_at = gate.now();
        let status = response.status().as_u16();
        if status == 200 {
            let bytes = match read_bounded_body(response, MAX_RESPONSE_BODY_BYTES).await {
                Ok(bytes) => bytes,
                Err(BodyReadError::TooLarge { .. }) => {
                    return Tried::Done(AttemptCompletion::Refused(
                        PostCallRefusal::MalformedAnswer {
                            detail: "response body exceeded maximum allowed size",
                        },
                    ));
                }
                Err(BodyReadError::Transport(error)) => {
                    let scrubbed = error.without_url();
                    let defect = CallDefect::Transport {
                        url: self.safe_url.clone(),
                        cause: redact_text(&scrubbed.to_string()),
                    };
                    return match judge_reqwest_error(&scrubbed, settings) {
                        Judgment::Unavailable(unavailable) => {
                            Tried::Unavailable(unavailable, defect)
                        }
                        Judgment::Defect | Judgment::Success => Tried::Defect(defect),
                    };
                }
            };
            return Tried::Done(parse_completion_body(&bytes));
        }
        // Leave error bodies unread for all non-200 responses.
        let judgment = judge_response(status, response.headers(), received_at, None, settings);
        classify_non_200_judgment(status, judgment, &self.safe_url)
    }
}

/// Classifies any non-200 HTTP response from status and outside-gate header
/// judgment alone (error body unread):
/// - 400, 413, 422 -> post-call refusal (`EndpointRejected`, no cooldown)
/// - 408, 425, 429, 502, 503, 504 -> temporary endpoint-wide wait preserving
///   `Retry-After` timing (promoting call-only 408/425 waits to endpoint scope)
/// - all other statuses (redirects, 401/402/403, 500, remaining 5xx) ->
///   operational defect retiring this endpoint regardless of `Retry-After`.
fn classify_non_200_judgment(
    status: u16,
    judgment: Judgment,
    safe_url: &str,
) -> Tried<AttemptCompletion, CallDefect> {
    if matches!(status, 400 | 413 | 422) {
        return Tried::Done(AttemptCompletion::Refused(
            PostCallRefusal::EndpointRejected { status },
        ));
    }
    let defect = CallDefect::UnexpectedStatus {
        url: safe_url.to_owned(),
        status,
    };
    if matches!(status, 408 | 425 | 429 | 502 | 503 | 504)
        && let Judgment::Unavailable(mut unavailable) = judgment
    {
        if unavailable.extent == Extent::Call {
            unavailable.extent = Extent::Scope;
        }
        return Tried::Unavailable(unavailable, defect);
    }
    Tried::Defect(defect)
}

fn completions_url(base: &url::Url) -> String {
    format!("{}/chat/completions", base.as_str().trim_end_matches('/'))
}

fn parse_completion_body(bytes: &[u8]) -> AttemptCompletion {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer {
            detail: "response body is not valid UTF-8",
        });
    };
    let Ok(parsed) = serde_json::from_str::<ChatCompletionResponse>(text) else {
        return AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer {
            detail: "response body is not valid chat-completions JSON",
        });
    };
    let Some(choice) = parsed.choices.into_iter().next() else {
        return AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer {
            detail: "response contained no choices",
        });
    };
    if choice.finish_reason.as_deref() != Some("stop") {
        // Strip the provider's finish_reason string at construction so
        // untrusted provider text never enters Debug, Display, or verdicts.
        return AttemptCompletion::Refused(PostCallRefusal::CutOff);
    }
    let Some(content) = choice.message.and_then(|msg| msg.content) else {
        return AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer {
            detail: "response choice omitted message content",
        });
    };
    if content.trim().is_empty() {
        return AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer {
            detail: "response choice contained empty content",
        });
    }
    AttemptCompletion::Answered(content)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use instrukt_outside::{Named, Reason, Unavailable};
    use jiff::Timestamp;

    use super::*;

    fn ts() -> Timestamp {
        "2026-11-28T10:00:00Z".parse().unwrap()
    }

    #[test]
    fn classify_non_200_treats_rejection_status_as_post_call_refusal() {
        let tried = classify_non_200_judgment(413, Judgment::Defect, "http://127.0.0.1:1/v1");
        assert!(
            matches!(
                tried,
                Tried::Done(AttemptCompletion::Refused(
                    PostCallRefusal::EndpointRejected { status: 413 }
                ))
            ),
            "tried={tried:?}"
        );
    }

    #[test]
    fn classify_non_200_promotes_call_scoped_temporary_status_to_endpoint_hold() {
        let named = Some(Named::After {
            delay: Duration::from_secs(17),
            received_at: ts(),
        });
        let judgment = Judgment::Unavailable(Unavailable {
            reason: Reason::Unavailable { status: Some(408) },
            extent: Extent::Call,
            named,
        });
        let tried = classify_non_200_judgment(408, judgment, "http://127.0.0.1:1/v1");
        let Tried::Unavailable(unavail, _) = tried else {
            panic!("expected temporary unavailability for 408, got {tried:?}");
        };
        assert_eq!(unavail.extent, Extent::Scope);
        assert_eq!(unavail.named, named);
    }

    #[test]
    fn classify_non_200_keeps_key_temporary_hold_and_retry_after() {
        let named = Some(Named::After {
            delay: Duration::from_secs(17),
            received_at: ts(),
        });
        let judgment = Judgment::Unavailable(Unavailable {
            reason: Reason::Unavailable { status: Some(429) },
            extent: Extent::Key,
            named,
        });
        let tried = classify_non_200_judgment(429, judgment, "http://127.0.0.1:1/v1");
        let Tried::Unavailable(unavail, _) = tried else {
            panic!("expected temporary unavailability for 429, got {tried:?}");
        };
        assert_eq!(unavail.extent, Extent::Key);
        assert_eq!(unavail.named, named);
    }

    #[test]
    fn classify_non_200_retires_terminal_status_as_defect_even_with_retry_after() {
        let temp_with_retry = Judgment::Unavailable(Unavailable {
            reason: Reason::Unavailable { status: Some(500) },
            extent: Extent::Call,
            named: Some(Named::After {
                delay: Duration::from_secs(60),
                received_at: ts(),
            }),
        });
        let tried = classify_non_200_judgment(500, temp_with_retry, "http://127.0.0.1:1/v1");
        assert!(
            matches!(
                tried,
                Tried::Defect(CallDefect::UnexpectedStatus { status: 500, .. })
            ),
            "500 must retire as defect even with Retry-After, got {tried:?}"
        );
    }

    #[test]
    fn parse_completion_body_checks_finish_before_content_and_strips_provider_text() {
        let cutoff = serde_json::json!({
            "choices": [{
                "finish_reason": "provider-injected-detail-xyz",
                "message": { "content": "partial answer" }
            }]
        })
        .to_string();
        let res = parse_completion_body(cutoff.as_bytes());
        assert_eq!(res, AttemptCompletion::Refused(PostCallRefusal::CutOff));
        assert!(!format!("{res:?}").contains("provider-injected-detail-xyz"));
    }

    #[test]
    fn parse_completion_body_treats_missing_finish_reason_as_cutoff() {
        let omitted = serde_json::json!({
            "choices": [{ "message": { "content": "no finish" } }]
        })
        .to_string();
        assert_eq!(
            parse_completion_body(omitted.as_bytes()),
            AttemptCompletion::Refused(PostCallRefusal::CutOff)
        );
    }

    #[test]
    fn parse_completion_body_rejects_invalid_utf8_as_malformed() {
        assert!(matches!(
            parse_completion_body(&[0xff, 0xfe]),
            AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer { .. })
        ));
    }

    #[test]
    fn parse_completion_body_rejects_invalid_json_as_malformed() {
        assert!(matches!(
            parse_completion_body(b"not-json"),
            AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer { .. })
        ));
    }

    #[test]
    fn parse_completion_body_rejects_empty_choices_as_malformed() {
        assert!(matches!(
            parse_completion_body(br#"{"choices":[]}"#),
            AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer { .. })
        ));
    }

    #[test]
    fn parse_completion_body_rejects_blank_content_as_malformed() {
        assert!(matches!(
            parse_completion_body(
                br#"{"choices":[{"finish_reason":"stop","message":{"content":"  "}}]}"#
            ),
            AttemptCompletion::Refused(PostCallRefusal::MalformedAnswer { .. })
        ));
    }

    #[test]
    fn parse_completion_body_accepts_stop_answer() {
        assert_eq!(
            parse_completion_body(
                br#"{"choices":[{"finish_reason":"stop","message":{"content":"done"}}]}"#
            ),
            AttemptCompletion::Answered("done".into())
        );
    }
}
