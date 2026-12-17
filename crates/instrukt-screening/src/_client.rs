//! Internal capability-free OpenAI-compatible HTTP client
//! (`project/instrukt/adr/0002-openai-compatible-direct-http-client`,
//! `project/instrukt/spec/feature/screening/capability-free-calls`).

mod attempt;

use std::fmt;
use std::time::Instant;

use instrukt_core::config::{
    Finding, LLM_SCREENING_KEY, LlmAdmission, LlmEndpointConfig, LlmEndpoints,
};
use instrukt_outside::{
    CallMeter, CallerWait, Gate, Key, Ordered, OrderedBudget, OrderedDecision, OrderedFailure,
    Settings, Tried, Wait,
};

use self::attempt::{AttemptCompletion, AttemptTarget, PostCallRefusal};

/// Default completion token bound for capability-free calls.
pub const DEFAULT_MAX_TOKENS: u32 = 1024;

/// Minimum allowed completion token bound.
pub const MIN_MAX_TOKENS: u32 = 1;

/// Maximum allowed completion token bound.
pub const MAX_MAX_TOKENS: u32 = 4096;

/// Maximum `200 OK` response body size buffered while streaming.
pub const MAX_RESPONSE_BODY_BYTES: usize = 1024 * 1024;

/// TCP/TLS connect timeout for each HTTP try.
pub const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const MULTIPLE_MALFORMED_DETAIL: &str = "endpoint returned a malformed answer";

/// Why a capability-free call or screening was refused before any HTTP request
/// was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryRefusal {
    /// Global `llm.screening` is absent from `~/.instrukt/instrukt.yaml`.
    Unconfigured,
    /// Global `llm` / `llm.screening` has configuration or secret findings.
    InvalidEndpoint(Vec<Finding>),
    /// Prompt or input text is empty or whitespace-only (zero words).
    EmptyInput,
    /// Requested `max_tokens` fell outside [`MIN_MAX_TOKENS`]..=[`MAX_MAX_TOKENS`].
    InvalidMaxTokens { given: u32, min: u32, max: u32 },
}

impl EntryRefusal {
    pub(crate) fn kind_label(&self) -> &'static str {
        match self {
            Self::Unconfigured => "unconfigured",
            Self::InvalidEndpoint(_) => "invalid_endpoint",
            Self::EmptyInput => "empty_input",
            Self::InvalidMaxTokens { .. } => "invalid_max_tokens",
        }
    }
}

impl fmt::Display for EntryRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unconfigured => write!(
                f,
                "llm.screening is not configured; set it with `instrukt config patch --global`"
            ),
            Self::InvalidEndpoint(findings) => {
                if findings.is_empty() {
                    return write!(
                        f,
                        "llm.screening configuration is invalid; run `instrukt config validate --global`"
                    );
                }
                let details: Vec<String> = findings
                    .iter()
                    .map(|finding| {
                        if finding.key.is_empty() {
                            finding.message.clone()
                        } else {
                            format!("{}: {}", finding.key, finding.message)
                        }
                    })
                    .collect();
                let joined = details.join("; ");
                let needs_validate_door = findings
                    .iter()
                    .any(|finding| !finding.message.contains("instrukt secrets set"));
                if needs_validate_door {
                    write!(
                        f,
                        "llm.screening is withheld ({joined}); run `instrukt config validate --global`"
                    )
                } else {
                    write!(f, "llm.screening is withheld ({joined})")
                }
            }
            Self::EmptyInput => write!(f, "input text is empty or whitespace-only"),
            Self::InvalidMaxTokens { given, min, max } => write!(
                f,
                "max_tokens {given} is outside the allowed range {min}..={max}"
            ),
        }
    }
}

/// Non-defect refusal returned by a capability-free call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallRefusal {
    /// Prerequisite or input check failed before any HTTP call.
    Entry(EntryRefusal),
    /// The model did not finish its answer with `finish_reason == "stop"`
    /// (provider finish string is stripped at construction).
    CutOff,
    /// Endpoint returned HTTP `400`, `413`, or `422` (request cannot be served).
    EndpointRejected { status: u16 },
    /// `200 OK` response exceeded [`MAX_RESPONSE_BODY_BYTES`], was invalid JSON, or lacked non-empty content.
    MalformedAnswer { detail: &'static str },
}

impl CallRefusal {
    fn kind_label(&self) -> &'static str {
        match self {
            Self::Entry(entry) => entry.kind_label(),
            Self::CutOff => "cut_off",
            Self::EndpointRejected { .. } => "endpoint_rejected",
            Self::MalformedAnswer { .. } => "malformed_answer",
        }
    }
}

impl fmt::Display for CallRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entry(entry) => write!(f, "{entry}"),
            Self::CutOff => write!(f, "model did not finish its answer"),
            Self::EndpointRejected { status } => {
                write!(f, "endpoint rejected request (HTTP {status})")
            }
            Self::MalformedAnswer { detail } => write!(f, "malformed endpoint answer: {detail}"),
        }
    }
}

/// Outcome of one capability-free call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallOutcome {
    /// Complete bounded text answer (`finish_reason == "stop"`).
    Answered(String),
    /// Refused at entry, or every configured endpoint ended in a post-call refusal.
    Refused(CallRefusal),
    /// At least one endpoint remains temporarily unavailable beyond the caller's wait bound.
    Waiting(Wait),
    /// Cancelled via `stop` before completing.
    Stopped,
}

/// Non-transient client, protocol, operational-exhaustion, or runtime defect
/// (never retried; never reported as a safety verdict).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallDefect {
    #[error("failed to build HTTP client: {0}")]
    HttpClient(String),
    #[error("HTTP transport error talking to {url}: {cause}")]
    Transport { url: String, cause: String },
    #[error("unexpected HTTP status {status} from {url}")]
    UnexpectedStatus { url: String, status: u16 },
    #[error("all configured screening endpoints failed ({count} operational defects)")]
    MultipleEndpointsFailed { count: usize },
    #[error("async runtime error: {0}")]
    Runtime(String),
    #[error("cryptographic random source unavailable")]
    RandomSource,
}

/// Synchronous wrapper around [`call_async`] using the workspace-shared Tokio
/// runtime bridge.
pub fn call(
    admission: &LlmAdmission<LlmEndpoints>,
    prompt: &str,
    max_tokens: Option<u32>,
    gate: &Gate,
    caller_wait: CallerWait,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<CallOutcome, CallDefect> {
    instrukt_outside::runtime::block_on(call_async(
        admission,
        prompt,
        max_tokens,
        gate,
        caller_wait,
        stop,
    ))
    .map_err(|error| CallDefect::Runtime(error.to_string()))?
}

/// Sends one single-message, tool-less OpenAI-compatible chat-completions call
/// across the admitted endpoints in declared failover order through `gate`.
pub async fn call_async(
    admission: &LlmAdmission<LlmEndpoints>,
    prompt: &str,
    max_tokens: Option<u32>,
    gate: &Gate,
    caller_wait: CallerWait,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<CallOutcome, CallDefect> {
    call_async_metered(admission, prompt, max_tokens, gate, None, caller_wait, stop).await
}

/// Like [`call_async`], recording every HTTP request into `meter` under `caller`.
pub async fn call_async_metered(
    admission: &LlmAdmission<LlmEndpoints>,
    prompt: &str,
    max_tokens: Option<u32>,
    gate: &Gate,
    meter: Option<(&CallMeter, &str)>,
    caller_wait: CallerWait,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<CallOutcome, CallDefect> {
    let budget = OrderedBudget::from_caller_wait(gate, caller_wait);
    call_with_budget(admission, prompt, max_tokens, gate, meter, budget, stop).await
}

pub(crate) async fn call_with_budget(
    admission: &LlmAdmission<LlmEndpoints>,
    prompt: &str,
    max_tokens: Option<u32>,
    gate: &Gate,
    meter: Option<(&CallMeter, &str)>,
    budget: OrderedBudget,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<CallOutcome, CallDefect> {
    let started = Instant::now();
    let endpoints = match check_entry(admission, prompt, max_tokens) {
        Ok(endpoints) => endpoints,
        Err(refusal) => {
            tracing::warn!(
                target: "instrukt_screening",
                event = "capability_free_call_refused",
                kind = refusal.kind_label(),
                duration_ms = started.elapsed().as_millis() as u64,
            );
            return Ok(CallOutcome::Refused(CallRefusal::Entry(refusal)));
        }
    };
    let max_tokens = max_tokens.unwrap_or(DEFAULT_MAX_TOKENS);
    if stop() {
        return Ok(CallOutcome::Stopped);
    }

    let targets: Vec<AttemptTarget<'_>> = endpoints
        .iter()
        .map(|endpoint| AttemptTarget::prepare(endpoint, meter))
        .collect();
    let keys: Vec<Key> = endpoints
        .iter()
        .enumerate()
        .map(|(index, endpoint)| endpoint_key(LLM_SCREENING_KEY, index, endpoint))
        .collect();
    let settings = Settings::default();

    // Emits one privacy-safe boundary diagnostic if this external call is
    // interrupted (via future drop on SIGINT/SIGTERM or via `stop()`), while
    // emitting nothing extra on ordinary completion.
    struct CallCompletionGuard {
        endpoint_count: usize,
        started: Instant,
        completed: bool,
    }

    impl Drop for CallCompletionGuard {
        fn drop(&mut self) {
            if !self.completed {
                tracing::warn!(
                    target: "instrukt_screening",
                    event = "capability_free_call_interrupted",
                    purpose = LLM_SCREENING_KEY,
                    endpoint_count = self.endpoint_count,
                    duration_ms = self.started.elapsed().as_millis() as u64,
                );
            }
        }
    }

    let mut guard = CallCompletionGuard {
        endpoint_count: targets.len(),
        started,
        completed: false,
    };

    let multi_endpoint = targets.len() > 1;
    let ordered = gate
        .call_ordered_async(
            &keys,
            &settings,
            budget,
            stop,
            |idx| {
                let target = &targets[idx];
                async move {
                    let tried = target.execute(prompt, max_tokens, gate, &settings).await;
                    if multi_endpoint && let Tried::Defect(ref defect) = tried {
                        tracing::warn!(
                            target: "instrukt_screening",
                            event = "capability_free_endpoint_defect",
                            purpose = LLM_SCREENING_KEY,
                            endpoint_index = idx,
                            error = %defect,
                        );
                    }
                    tried
                }
            },
            |_, completion| match completion {
                AttemptCompletion::Answered(answer) => OrderedDecision::Accept(answer),
                AttemptCompletion::Refused(refusal) => OrderedDecision::Continue(refusal),
            },
        )
        .await;

    // Re-check `stop` before emitting any result (including errors) so
    // cancellation never yields a late verdict or defect; dropping `guard`
    // records the interruption.
    if stop() {
        return Ok(CallOutcome::Stopped);
    }

    guard.completed = true;
    let duration_ms = started.elapsed().as_millis() as u64;
    match ordered {
        Ordered::Accepted(answer) => {
            tracing::debug!(
                target: "instrukt_screening",
                event = "capability_free_call_completed",
                purpose = LLM_SCREENING_KEY,
                duration_ms,
            );
            Ok(CallOutcome::Answered(answer))
        }
        Ordered::Wait(wait) => Ok(CallOutcome::Waiting(wait)),
        Ordered::Stopped => {
            guard.completed = false;
            Ok(CallOutcome::Stopped)
        }
        Ordered::Exhausted(failures) => match reduce_exhausted(failures) {
            Ok(refusal) => {
                tracing::warn!(
                    target: "instrukt_screening",
                    event = "capability_free_call_refused",
                    purpose = LLM_SCREENING_KEY,
                    kind = refusal.kind_label(),
                    duration_ms,
                );
                Ok(CallOutcome::Refused(refusal))
            }
            Err(defect) => {
                tracing::error!(
                    target: "instrukt_screening",
                    event = "capability_free_call_failed",
                    purpose = LLM_SCREENING_KEY,
                    error = %defect,
                    duration_ms,
                );
                Err(defect)
            }
        },
    }
}

/// Builds the outside-gate cooldown key for one endpoint occurrence.
///
/// Places `purpose`, `index`, and an opaque SHA-256 digest of unambiguously
/// framed `(base_url, model)` in the scope itself because `Key::scope_key`
/// drops `item`. Different positions (including identical duplicates) survive
/// scope outages independently, secret rotation and timeout edits preserve
/// active cooldowns, and wait reports expose no raw URL path, model name, or
/// credential material.
fn endpoint_key(purpose: &str, index: usize, endpoint: &LlmEndpointConfig) -> Key {
    let url = endpoint.url.as_str();
    let model = endpoint.model.as_str();
    let framed = format!("{}:{}\0{}:{}", url.len(), url, model.len(), model);
    let digest = instrukt_core::digest::sha256_hex(framed.as_bytes());
    Key::new("llm", [purpose.to_owned(), index.to_string(), digest])
}

/// Reduces terminal evidence after every configured endpoint retires without
/// answering, independently of endpoint declaration order:
/// - Any operational defect -> preserve the sole defect, or emit a fixed
///   multiple-defect summary (including when mixed with refusals).
/// - All post-call refusals -> `MalformedAnswer` before `CutOff` before lowest
///   observed `EndpointRejected` HTTP status, with fixed descriptions.
fn reduce_exhausted(
    failures: Vec<OrderedFailure<PostCallRefusal, CallDefect>>,
) -> Result<CallRefusal, CallDefect> {
    let mut defects = Vec::new();
    let mut malformed: Vec<&'static str> = Vec::new();
    let mut saw_cutoff = false;
    let mut lowest_rejected: Option<u16> = None;

    for failure in failures {
        match failure {
            OrderedFailure::Defect { error, .. } => defects.push(error),
            OrderedFailure::Completed { value, .. } => match value {
                PostCallRefusal::MalformedAnswer { detail } => malformed.push(detail),
                PostCallRefusal::CutOff => saw_cutoff = true,
                PostCallRefusal::EndpointRejected { status } => {
                    lowest_rejected = Some(match lowest_rejected {
                        Some(current) => current.min(status),
                        None => status,
                    });
                }
            },
        }
    }

    if !defects.is_empty() {
        return Err(if defects.len() == 1 {
            defects
                .into_iter()
                .next()
                .unwrap_or(CallDefect::MultipleEndpointsFailed { count: 1 })
        } else {
            CallDefect::MultipleEndpointsFailed {
                count: defects.len(),
            }
        });
    }

    if !malformed.is_empty() {
        let detail = if malformed.len() == 1 {
            malformed[0]
        } else {
            MULTIPLE_MALFORMED_DETAIL
        };
        return Ok(CallRefusal::MalformedAnswer { detail });
    }
    if saw_cutoff {
        return Ok(CallRefusal::CutOff);
    }
    if let Some(status) = lowest_rejected {
        return Ok(CallRefusal::EndpointRejected { status });
    }
    Err(CallDefect::MultipleEndpointsFailed { count: 0 })
}

pub(crate) fn check_admission(
    admission: &LlmAdmission<LlmEndpoints>,
) -> Result<&LlmEndpoints, EntryRefusal> {
    match admission {
        LlmAdmission::Unconfigured => Err(EntryRefusal::Unconfigured),
        LlmAdmission::Withheld(findings) => Err(EntryRefusal::InvalidEndpoint(findings.clone())),
        LlmAdmission::Admitted(endpoints) => Ok(endpoints),
    }
}

fn check_entry<'a>(
    admission: &'a LlmAdmission<LlmEndpoints>,
    prompt: &str,
    max_tokens: Option<u32>,
) -> Result<&'a LlmEndpoints, EntryRefusal> {
    if prompt.split_whitespace().next().is_none() {
        return Err(EntryRefusal::EmptyInput);
    }
    let endpoints = check_admission(admission)?;
    let requested = max_tokens.unwrap_or(DEFAULT_MAX_TOKENS);
    if !(MIN_MAX_TOKENS..=MAX_MAX_TOKENS).contains(&requested) {
        return Err(EntryRefusal::InvalidMaxTokens {
            given: requested,
            min: MIN_MAX_TOKENS,
            max: MAX_MAX_TOKENS,
        });
    }
    Ok(endpoints)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, SecretValue, inspect_global_screening};
    use instrukt_core::home::{Home, Opening};

    use super::*;

    fn configured_admission() -> LlmAdmission<LlmEndpoints> {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf()).opened(Opening::Read);
        let yaml = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: plain-model\n"
        );
        instrukt_core::fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
        inspect_global_screening(&home).unwrap()
    }

    #[test]
    fn check_entry_refuses_unconfigured_admission() {
        assert_eq!(
            check_entry(&LlmAdmission::Unconfigured, "hello", None),
            Err(EntryRefusal::Unconfigured)
        );
    }

    #[test]
    fn check_entry_refuses_empty_prompt() {
        assert_eq!(
            check_entry(&configured_admission(), "   \n\t ", None),
            Err(EntryRefusal::EmptyInput)
        );
    }

    #[test]
    fn check_entry_refuses_out_of_range_max_tokens() {
        let given = MAX_MAX_TOKENS + 1;
        assert_eq!(
            check_entry(&configured_admission(), "hello", Some(given)),
            Err(EntryRefusal::InvalidMaxTokens {
                given,
                min: MIN_MAX_TOKENS,
                max: MAX_MAX_TOKENS,
            })
        );
    }

    #[test]
    fn endpoint_key_isolates_slots_and_destinations_while_surviving_secret_and_timeout_edits() {
        let ep_a = LlmEndpointConfig {
            url: url::Url::parse("https://api.example.test/secret-path/v1").unwrap(),
            model: "private-model-name".into(),
            api_key: Some(SecretValue::new("sk-old-secret".into())),
            timeout: Duration::from_secs(15),
        };
        let ep_a_rotated = LlmEndpointConfig {
            api_key: Some(SecretValue::new("sk-new-secret".into())),
            timeout: Duration::from_secs(60),
            ..ep_a.clone()
        };
        let ep_b_same_host = LlmEndpointConfig {
            url: url::Url::parse("https://api.example.test/secret-path/v1").unwrap(),
            model: "other-model".into(),
            api_key: None,
            timeout: Duration::from_secs(15),
        };

        let k0 = endpoint_key(LLM_SCREENING_KEY, 0, &ep_a);
        let k0_rotated = endpoint_key(LLM_SCREENING_KEY, 0, &ep_a_rotated);
        let k1_dup = endpoint_key(LLM_SCREENING_KEY, 1, &ep_a);
        let k0_replaced = endpoint_key(LLM_SCREENING_KEY, 0, &ep_b_same_host);

        assert_eq!(k0, k0_rotated, "secret/timeout changes keep slot identity");
        assert_ne!(
            k0, k1_dup,
            "duplicate entries in different slots stay independent"
        );
        assert_ne!(
            k0, k0_replaced,
            "replacing destination in slot resets identity"
        );

        // Unambiguous length-prefixed framing prevents boundary collisions.
        let frame_a = LlmEndpointConfig {
            url: url::Url::parse("https://api.example.test/ab").unwrap(),
            model: "c".into(),
            api_key: None,
            timeout: Duration::from_secs(10),
        };
        let frame_b = LlmEndpointConfig {
            url: url::Url::parse("https://api.example.test/a").unwrap(),
            model: "bc".into(),
            api_key: None,
            timeout: Duration::from_secs(10),
        };
        assert_ne!(
            endpoint_key(LLM_SCREENING_KEY, 0, &frame_a),
            endpoint_key(LLM_SCREENING_KEY, 0, &frame_b)
        );

        // Display omits raw URL path, model name, and credentials.
        let rendered = k0.to_string();
        assert!(rendered.starts_with("screening/0/"), "rendered={rendered}");
        assert!(!rendered.contains("secret-path"));
        assert!(!rendered.contains("private-model-name"));
        assert!(!rendered.contains("sk-old-secret"));
    }

    #[test]
    fn reduce_exhausted_is_order_independent_for_defects_mixed_and_refusals() {
        let auth_defect = CallDefect::UnexpectedStatus {
            url: "https://a.example.test/v1/chat/completions".into(),
            status: 401,
        };
        let server_defect = CallDefect::UnexpectedStatus {
            url: "https://b.example.test/v1/chat/completions".into(),
            status: 500,
        };

        // Sole defect mixed with refusal in either order preserves that sole defect.
        let left = reduce_exhausted(vec![
            OrderedFailure::Completed {
                index: 0,
                value: PostCallRefusal::EndpointRejected { status: 413 },
            },
            OrderedFailure::Defect {
                index: 1,
                error: auth_defect.clone(),
            },
        ]);
        let right = reduce_exhausted(vec![
            OrderedFailure::Defect {
                index: 0,
                error: auth_defect.clone(),
            },
            OrderedFailure::Completed {
                index: 1,
                value: PostCallRefusal::EndpointRejected { status: 413 },
            },
        ]);
        assert_eq!(left, Err(auth_defect.clone()));
        assert_eq!(right, Err(auth_defect.clone()));

        // Multiple defects in either order produce the fixed multi-defect summary.
        let multi_a = reduce_exhausted(vec![
            OrderedFailure::Defect {
                index: 0,
                error: auth_defect.clone(),
            },
            OrderedFailure::Defect {
                index: 1,
                error: server_defect.clone(),
            },
        ]);
        let multi_b = reduce_exhausted(vec![
            OrderedFailure::Defect {
                index: 0,
                error: server_defect,
            },
            OrderedFailure::Defect {
                index: 1,
                error: auth_defect,
            },
        ]);
        assert_eq!(
            multi_a,
            Err(CallDefect::MultipleEndpointsFailed { count: 2 })
        );
        assert_eq!(
            multi_b,
            Err(CallDefect::MultipleEndpointsFailed { count: 2 })
        );

        // All-refusal priority: MalformedAnswer > CutOff > lowest EndpointRejected status.
        let malformed_wins = reduce_exhausted(vec![
            OrderedFailure::Completed {
                index: 0,
                value: PostCallRefusal::EndpointRejected { status: 400 },
            },
            OrderedFailure::Completed {
                index: 1,
                value: PostCallRefusal::CutOff,
            },
            OrderedFailure::Completed {
                index: 2,
                value: PostCallRefusal::MalformedAnswer {
                    detail: "response contained no choices",
                },
            },
        ]);
        assert_eq!(
            malformed_wins,
            Ok(CallRefusal::MalformedAnswer {
                detail: "response contained no choices"
            })
        );

        // Multiple distinct malformed answers produce an order-independent fixed description.
        let two_malformed_a = reduce_exhausted(vec![
            OrderedFailure::Completed {
                index: 0,
                value: PostCallRefusal::MalformedAnswer { detail: "a" },
            },
            OrderedFailure::Completed {
                index: 1,
                value: PostCallRefusal::MalformedAnswer { detail: "b" },
            },
        ]);
        let two_malformed_b = reduce_exhausted(vec![
            OrderedFailure::Completed {
                index: 0,
                value: PostCallRefusal::MalformedAnswer { detail: "b" },
            },
            OrderedFailure::Completed {
                index: 1,
                value: PostCallRefusal::MalformedAnswer { detail: "a" },
            },
        ]);
        assert_eq!(
            two_malformed_a,
            Ok(CallRefusal::MalformedAnswer {
                detail: MULTIPLE_MALFORMED_DETAIL
            })
        );
        assert_eq!(two_malformed_a, two_malformed_b);

        // CutOff beats EndpointRejected regardless of order.
        let cutoff_wins = reduce_exhausted(vec![
            OrderedFailure::Completed {
                index: 0,
                value: PostCallRefusal::EndpointRejected { status: 400 },
            },
            OrderedFailure::Completed {
                index: 1,
                value: PostCallRefusal::CutOff,
            },
        ]);
        assert_eq!(cutoff_wins, Ok(CallRefusal::CutOff));
        assert_eq!(
            CallRefusal::CutOff.to_string(),
            "model did not finish its answer"
        );

        // Lowest observed HTTP rejection status wins regardless of order.
        let lowest = reduce_exhausted(vec![
            OrderedFailure::Completed {
                index: 0,
                value: PostCallRefusal::EndpointRejected { status: 422 },
            },
            OrderedFailure::Completed {
                index: 1,
                value: PostCallRefusal::EndpointRejected { status: 400 },
            },
            OrderedFailure::Completed {
                index: 2,
                value: PostCallRefusal::EndpointRejected { status: 413 },
            },
        ]);
        assert_eq!(lowest, Ok(CallRefusal::EndpointRejected { status: 400 }));
    }
}
