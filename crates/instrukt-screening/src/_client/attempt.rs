//! Single OpenAI-compatible chat-completions HTTP attempt
//! (`project/instrukt/adr/0002-openai-compatible-direct-http-client`).

use instrukt_core::config::LlmEndpointConfig;
use instrukt_outside::http::{
    BodyReadError, ClientConfig, Judgment, build_client, judge_reqwest_error, judge_response,
    read_bounded_body, redact_url, send_metered,
};
use instrukt_outside::{CallKey, CallMeter, ChargeRule, Gate, Settings, Tried};
use serde::{Deserialize, Serialize};

use super::{CONNECT_TIMEOUT, CallDefect, CallOutcome, CallRefusal, MAX_RESPONSE_BODY_BYTES};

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

    pub(super) fn safe_url(&self) -> &str {
        &self.safe_url
    }

    pub(super) async fn execute(
        &self,
        prompt: &str,
        max_tokens: u32,
        gate: &Gate,
        settings: &Settings<'_>,
    ) -> Tried<CallOutcome, CallDefect> {
        let client = match build_client(&ClientConfig {
            connect_timeout: CONNECT_TIMEOUT,
            request_timeout: self.endpoint.timeout,
            follow_redirects: false,
            ..ClientConfig::default()
        }) {
            Ok(client) => client,
            Err(error) => {
                return Tried::Defect(CallDefect::HttpClient(error.without_url().to_string()));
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
                    cause: scrubbed.to_string(),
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
                    return Tried::Done(CallOutcome::Refused(CallRefusal::MalformedAnswer {
                        detail: "response body exceeded maximum allowed size",
                    }));
                }
                Err(BodyReadError::Transport(error)) => {
                    let defect = CallDefect::Transport {
                        url: self.safe_url.clone(),
                        cause: error.to_string(),
                    };
                    return match judge_reqwest_error(&error, settings) {
                        Judgment::Unavailable(unavailable) => {
                            Tried::Unavailable(unavailable, defect)
                        }
                        Judgment::Defect | Judgment::Success => Tried::Defect(defect),
                    };
                }
            };
            return Tried::Done(parse_completion_body(&bytes));
        }
        if matches!(status, 400 | 413 | 422) {
            return Tried::Done(CallOutcome::Refused(CallRefusal::EndpointRejected {
                status,
            }));
        }
        if status < 400 {
            return Tried::Defect(CallDefect::UnexpectedStatus {
                url: self.safe_url.clone(),
                status,
            });
        }
        let judgment = judge_response(status, response.headers(), received_at, None, settings);
        let defect = CallDefect::UnexpectedStatus {
            url: self.safe_url.clone(),
            status,
        };
        match judgment {
            Judgment::Unavailable(unavailable) => Tried::Unavailable(unavailable, defect),
            Judgment::Defect | Judgment::Success => Tried::Defect(defect),
        }
    }
}

fn completions_url(base: &url::Url) -> String {
    format!("{}/chat/completions", base.as_str().trim_end_matches('/'))
}

fn parse_completion_body(bytes: &[u8]) -> CallOutcome {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return CallOutcome::Refused(CallRefusal::MalformedAnswer {
            detail: "response body is not valid UTF-8",
        });
    };
    let Ok(parsed) = serde_json::from_str::<ChatCompletionResponse>(text) else {
        return CallOutcome::Refused(CallRefusal::MalformedAnswer {
            detail: "response body is not valid chat-completions JSON",
        });
    };
    let Some(choice) = parsed.choices.into_iter().next() else {
        return CallOutcome::Refused(CallRefusal::MalformedAnswer {
            detail: "response contained no choices",
        });
    };
    if choice.finish_reason.as_deref() != Some("stop") {
        return CallOutcome::Refused(CallRefusal::CutOff {
            finish_reason: choice.finish_reason,
        });
    }
    let Some(content) = choice.message.and_then(|msg| msg.content) else {
        return CallOutcome::Refused(CallRefusal::MalformedAnswer {
            detail: "response choice omitted message content",
        });
    };
    if content.trim().is_empty() {
        return CallOutcome::Refused(CallRefusal::MalformedAnswer {
            detail: "response choice contained empty content",
        });
    }
    CallOutcome::Answered(content)
}
