//! Product feedback wire envelope, cluster stream convergence, and direct
//! one-way HTTPS submission
//! (`project/instrukt/spec/feature/runner/product-feedback`).

mod _curation;
mod _stream;

pub use _curation::{FEEDBACK_PASS_BUDGET, run_curation_pass};
pub use _stream::{
    FEEDBACK_ACK_WAIT, FEEDBACK_CLUSTER_TIMEOUT, FEEDBACK_CONSUMER, FEEDBACK_MAX_AGE,
    FEEDBACK_MAX_MESSAGES, FEEDBACK_MAX_MSG_SIZE, FEEDBACK_STREAM, FEEDBACK_SUBJECT,
    FeedbackStreamInspection, connect_feedback_cluster_sync, converge_feedback_stream,
    desired_consumer_config, desired_stream_config, inspect_feedback_stream,
    publish_feedback_within,
};

use std::time::Duration;

use http::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use instrukt_core::config::FeedbackSenderConfig;
use instrukt_outside::http::{
    ClientConfig, build_direct_single_send_client, origin_scope, reqwest_error_reached_wire,
    send_metered,
};
use instrukt_outside::{CallKey, CallMeter, ChargeRule};
use serde::{Deserialize, Serialize};

/// Maximum admitted plain-text observation length in UTF-8 bytes.
pub const MAX_FEEDBACK_TEXT_BYTES: usize = 1024;

/// Maximum admitted wire JSON payload size in bytes.
pub const MAX_FEEDBACK_WIRE_BYTES: usize = 8 * 1024;

/// Connect timeout for one direct feedback POST.
pub const FEEDBACK_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Total request timeout for one direct feedback POST.
pub const FEEDBACK_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Reserved ingress path for receive-only feedback intake.
pub const FEEDBACK_HTTP_PATH: &str = "/hooks/inbound/feedback";

/// Distinctive `405` body returned by `/hooks/inbound/feedback` on disallowed methods.
pub const FEEDBACK_METHOD_NOT_ALLOWED_BODY: &str = "feedback intake requires POST\n";

/// Validation refusal for a feedback observation or wire payload.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FeedbackValidationError {
    #[error("feedback text must not be empty or whitespace-only")]
    EmptyText,
    #[error(
        "feedback text exceeds the {MAX_FEEDBACK_TEXT_BYTES}-byte UTF-8 limit ({actual} bytes)"
    )]
    TextTooLarge { actual: usize },
    #[error("feedback payload exceeds the {MAX_FEEDBACK_WIRE_BYTES}-byte wire limit")]
    WireTooLarge,
    #[error("malformed feedback JSON payload: must be `{{\"text\":\"...\"}}` with no extra fields")]
    MalformedWire,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFeedbackWire {
    text: String,
}

/// Validated, minimal feedback wire envelope (`{"text":"..."}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeedbackSubmission {
    text: String,
}

impl FeedbackSubmission {
    /// Validates plain-text observation length against [`MAX_FEEDBACK_TEXT_BYTES`]
    /// and verifies its JSON wire encoding fits within [`MAX_FEEDBACK_WIRE_BYTES`].
    pub fn new(raw: &str) -> Result<Self, FeedbackValidationError> {
        if raw.trim().is_empty() {
            return Err(FeedbackValidationError::EmptyText);
        }
        if raw.len() > MAX_FEEDBACK_TEXT_BYTES {
            return Err(FeedbackValidationError::TextTooLarge { actual: raw.len() });
        }
        let submission = Self {
            text: raw.to_owned(),
        };
        let wire = submission.to_wire_bytes()?;
        if wire.len() > MAX_FEEDBACK_WIRE_BYTES {
            return Err(FeedbackValidationError::WireTooLarge);
        }
        Ok(submission)
    }

    /// Plain-text observation carried by this envelope.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Encodes `{"text":"..."}` as compact UTF-8 JSON bytes.
    pub fn to_wire_bytes(&self) -> Result<Vec<u8>, FeedbackValidationError> {
        let bytes = serde_json::to_vec(self).map_err(|_| FeedbackValidationError::MalformedWire)?;
        if bytes.len() > MAX_FEEDBACK_WIRE_BYTES {
            return Err(FeedbackValidationError::WireTooLarge);
        }
        Ok(bytes)
    }

    /// Decodes a wire JSON payload strictly: enforces [`MAX_FEEDBACK_WIRE_BYTES`],
    /// rejects trailing bytes, unknown fields, duplicate `"text"` keys,
    /// non-string values, blank text, and text exceeding [`MAX_FEEDBACK_TEXT_BYTES`].
    pub fn decode_strict(bytes: &[u8]) -> Result<Self, FeedbackValidationError> {
        if bytes.len() > MAX_FEEDBACK_WIRE_BYTES {
            return Err(FeedbackValidationError::WireTooLarge);
        }
        let raw: RawFeedbackWire =
            serde_json::from_slice(bytes).map_err(|_| FeedbackValidationError::MalformedWire)?;
        Self::new(&raw.text)
    }
}

/// Failure sending one feedback observation. Never embeds bearer tokens, raw
/// URL query parameters, or observation prose.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FeedbackSendError {
    #[error("cannot prepare HTTPS client for feedback submission: {0}")]
    ClientBuild(String),
    #[error(
        "feedback submission refused: collector returned HTTP {status} redirect (redirects are disabled)"
    )]
    Redirect { status: u16 },
    #[error("feedback submission refused: collector rejected credentials (HTTP {status})")]
    Unauthorized { status: u16 },
    #[error("feedback submission rejected by collector (HTTP {status})")]
    Rejected { status: u16 },
    #[error("feedback collector temporarily unavailable (HTTP {status})")]
    CollectorUnavailable { status: u16 },
    #[error("could not reach feedback collector: {detail}")]
    Transport { detail: String },
    #[error(
        "feedback submission outcome is unknown ({detail}); do not assume it was rejected before resending"
    )]
    UnknownOutcome { detail: String },
}

/// Sends one validated observation as a direct, non-redirecting, non-retrying
/// HTTPS POST, metering origin-only standing and dropping the response body.
pub async fn submit_async(
    config: &FeedbackSenderConfig,
    submission: &FeedbackSubmission,
    meter: &CallMeter,
) -> Result<(), FeedbackSendError> {
    let body = submission
        .to_wire_bytes()
        .map_err(|error| FeedbackSendError::ClientBuild(error.to_string()))?;
    let client = build_direct_single_send_client(&ClientConfig {
        connect_timeout: FEEDBACK_CONNECT_TIMEOUT,
        request_timeout: FEEDBACK_REQUEST_TIMEOUT,
        user_agent: "instrukt".to_owned(),
        follow_redirects: false,
    })
    .map_err(|error| FeedbackSendError::ClientBuild(error.without_url().to_string()))?;

    let mut request = client
        .post(config.destination().as_str())
        .header(CONTENT_TYPE, "application/json")
        .body(body);

    if let Some(secret) = config.secret() {
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", secret.expose()))
            .map_err(|_| FeedbackSendError::ClientBuild("invalid bearer credential".into()))?;
        auth.set_sensitive(true);
        request = request.header(AUTHORIZATION, auth);
    }

    let key = CallKey::new(
        "feedback",
        origin_scope(config.destination().as_str()),
        "feedback",
    );
    let response = match send_metered(request, meter, &key, ChargeRule::AllCharged).await {
        Ok(response) => response,
        Err(error) => return Err(classify_transport_error(error)),
    };
    let status = response.status().as_u16();
    // Drop the response immediately without reading or echoing any response body.
    drop(response);

    classify_status(status)
}

fn classify_status(status: u16) -> Result<(), FeedbackSendError> {
    match status {
        200..=299 => Ok(()),
        300..=399 => Err(FeedbackSendError::Redirect { status }),
        401 | 403 => Err(FeedbackSendError::Unauthorized { status }),
        400..=499 => Err(FeedbackSendError::Rejected { status }),
        _ => Err(FeedbackSendError::CollectorUnavailable { status }),
    }
}

fn classify_transport_error(error: reqwest::Error) -> FeedbackSendError {
    let reached_wire = reqwest_error_reached_wire(&error);
    let timed_out = error.is_timeout();
    let scrubbed = error.without_url().to_string();
    classify_wire_outcome(reached_wire, timed_out, scrubbed)
}

fn classify_wire_outcome(
    reached_wire: bool,
    timed_out: bool,
    scrubbed: String,
) -> FeedbackSendError {
    if !reached_wire {
        let detail = if timed_out {
            "connection timed out before sending".to_owned()
        } else {
            scrubbed
        };
        return FeedbackSendError::Transport { detail };
    }
    let detail = if timed_out {
        "request timed out awaiting collector response".to_owned()
    } else {
        format!("interrupted while awaiting collector response: {scrubbed}")
    };
    FeedbackSendError::UnknownOutcome { detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submission_counts_utf8_bytes() {
        // Blank and whitespace-only observations are refused.
        assert_eq!(
            FeedbackSubmission::new(""),
            Err(FeedbackValidationError::EmptyText)
        );
        assert_eq!(
            FeedbackSubmission::new("   \n\t  "),
            Err(FeedbackValidationError::EmptyText)
        );

        // 256 four-byte emoji = 1,024 UTF-8 bytes -> admitted.
        let exact = "🦀".repeat(256);
        assert_eq!(exact.len(), MAX_FEEDBACK_TEXT_BYTES);
        assert_eq!(exact.chars().count(), 256);
        let ok = FeedbackSubmission::new(&exact).unwrap();
        assert_eq!(ok.text(), exact);
        let wire = ok.to_wire_bytes().unwrap();
        assert!(wire.len() <= MAX_FEEDBACK_WIRE_BYTES);
        assert_eq!(FeedbackSubmission::decode_strict(&wire).unwrap(), ok);

        // 1,025 UTF-8 bytes (still only 257 chars) -> rejected on byte count.
        let over = format!("{exact}a");
        assert_eq!(over.len(), MAX_FEEDBACK_TEXT_BYTES + 1);
        assert_eq!(
            FeedbackSubmission::new(&over),
            Err(FeedbackValidationError::TextTooLarge {
                actual: MAX_FEEDBACK_TEXT_BYTES + 1
            })
        );
    }

    #[test]
    fn duplicate_text_is_rejected() {
        let payload = br#"{"text":"first","text":"second"}"#;
        assert_eq!(
            FeedbackSubmission::decode_strict(payload),
            Err(FeedbackValidationError::MalformedWire)
        );
    }

    #[test]
    fn extra_field_is_rejected() {
        let payload = br#"{"text":"clean observation","company":"acme"}"#;
        assert_eq!(
            FeedbackSubmission::decode_strict(payload),
            Err(FeedbackValidationError::MalformedWire)
        );
        let trailing = br#"{"text":"clean observation"} {"text":"extra"}"#;
        assert_eq!(
            FeedbackSubmission::decode_strict(trailing),
            Err(FeedbackValidationError::MalformedWire)
        );
    }

    #[test]
    fn classify_status_accepts_2xx() {
        assert_eq!(classify_status(202), Ok(()));
    }

    #[test]
    fn classify_status_refuses_redirects() {
        assert_eq!(
            classify_status(307),
            Err(FeedbackSendError::Redirect { status: 307 })
        );
    }

    #[test]
    fn classify_status_marks_unauthorized() {
        assert_eq!(
            classify_status(401),
            Err(FeedbackSendError::Unauthorized { status: 401 })
        );
        assert_eq!(
            classify_status(403),
            Err(FeedbackSendError::Unauthorized { status: 403 })
        );
    }

    #[test]
    fn classify_status_marks_client_rejection() {
        assert_eq!(
            classify_status(400),
            Err(FeedbackSendError::Rejected { status: 400 })
        );
    }

    #[test]
    fn classify_status_marks_server_unavailable() {
        assert_eq!(
            classify_status(503),
            Err(FeedbackSendError::CollectorUnavailable { status: 503 })
        );
    }

    #[test]
    fn pre_wire_timeout_is_transport_error() {
        assert_eq!(
            classify_wire_outcome(false, true, "connect timeout".into()),
            FeedbackSendError::Transport {
                detail: "connection timed out before sending".into(),
            }
        );
    }

    #[test]
    fn pre_wire_connect_failure_is_transport_error() {
        assert_eq!(
            classify_wire_outcome(false, false, "connection refused".into()),
            FeedbackSendError::Transport {
                detail: "connection refused".into(),
            }
        );
    }

    #[test]
    fn post_wire_timeout_is_unknown_outcome() {
        assert_eq!(
            classify_wire_outcome(true, true, "timed out".into()),
            FeedbackSendError::UnknownOutcome {
                detail: "request timed out awaiting collector response".into(),
            }
        );
    }

    #[test]
    fn post_wire_interruption_is_unknown_outcome() {
        assert_eq!(
            classify_wire_outcome(true, false, "unexpected eof".into()),
            FeedbackSendError::UnknownOutcome {
                detail: "interrupted while awaiting collector response: unexpected eof".into(),
            }
        );
    }
}
