//! GitHub API error model, wire-reach classification, outside-gate mapping, and
//! rate-limit rules shared across the `work` GitHub client and its siblings.

use jiff::Timestamp;
use serde_json::Value;

const SECONDARY_WAIT_SECONDS: i64 = 60;

/// A GitHub request did not succeed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitHubError {
    #[error(transparent)]
    App(#[from] instrukt_core::github::AppError),
    #[error(transparent)]
    OperationApp(OperationAppError),
    #[error("GitHub is unreachable ({0})")]
    Unreachable(String),
    #[error("GitHub connection was interrupted ({0})")]
    TransportInterrupted(String),
    #[error("GitHub deferred requests (rate limited)")]
    RateLimited { until: Option<Timestamp> },
    #[error("GitHub refused the credentials ({status})")]
    Unauthorized { status: u16 },
    #[error("GitHub has no {path}")]
    NotFound { path: String },
    #[error("GitHub refused {method} {path} as invalid ({status}): {detail}")]
    Invalid {
        method: &'static str,
        path: String,
        status: u16,
        detail: String,
    },
    #[error("GitHub answered {method} {path} with {status}: {message}")]
    Status {
        method: &'static str,
        path: String,
        status: u16,
        message: String,
    },
    #[error("GitHub answered POST /graphql with {status}: {message}")]
    Refused { status: u16, message: String },
    /// GraphQL's `NOT_FOUND`: the subject does not exist, or this credential
    /// may not see it. GitHub does not say which.
    #[error("GitHub answered POST /graphql with {status}: {message}")]
    Unresolved { status: u16, message: String },
    #[error("GitHub's answer to {path} is not readable: {message}")]
    Decode { path: String, message: String },
    #[error("GitHub edit history for {node_id} cannot be verified: {detail}")]
    IncompleteOrDeletedEditor { node_id: String, detail: String },
}

impl GitHubError {
    /// Whether this error represents temporary unavailability of GitHub or its
    /// App API (waited out under the outside gate, never published as a refusal
    /// or maintenance obstruction). Shared by `classify_for_gate` and
    /// `work/_proposals.rs`.
    pub(super) fn is_temporary_unavailability(&self) -> bool {
        matches!(
            self,
            Self::Unreachable(_)
                | Self::TransportInterrupted(_)
                | Self::RateLimited { .. }
                | Self::Status { status: 500.., .. }
                | Self::App(
                    instrukt_core::github::AppError::Unreachable
                        | instrukt_core::github::AppError::RateLimited { .. }
                )
        )
    }

    /// Whether a write that ended in this error may already have been accepted
    /// by GitHub (post-send transport interruption, 5xx answer, or unreadable
    /// response body). Pre-wire connect failures, 4xx refusals, and rate-limit
    /// denials are known not to have applied the write.
    pub(super) fn write_outcome_unknown(&self) -> bool {
        matches!(
            self,
            Self::TransportInterrupted(_)
                | Self::Status { status: 500.., .. }
                | Self::Decode { .. }
        )
    }

    /// Whether this error is a transport-layer failure (either pre-wire
    /// unreachable or post-send interrupted).
    pub(super) fn is_transport(&self) -> bool {
        matches!(self, Self::Unreachable(_) | Self::TransportInterrupted(_))
    }

    /// Whether GitHub says what the request names is not there. Asking again
    /// changes nothing until someone changes that on GitHub.
    pub(super) fn is_absence(&self) -> bool {
        matches!(
            self,
            Self::NotFound { .. } | Self::Unresolved { .. } | Self::Status { status: 410, .. }
        )
    }

    /// Whether the failure concerns GitHub's reach rather than one request.
    pub(crate) fn is_reach(&self) -> bool {
        matches!(
            self,
            GitHubError::Unreachable(_)
                | GitHubError::TransportInterrupted(_)
                | GitHubError::App(_)
                | GitHubError::RateLimited { .. }
                | GitHubError::Unauthorized { .. }
        )
    }
}

/// Why one todo's operation-selected App cannot serve its operation. Only
/// [`super::_github::GitHub::app_failure`] makes one, so it never holds an
/// unreachable, throttled or unavailable App API.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(transparent)]
pub struct OperationAppError(pub(super) instrukt_core::github::AppError);

impl From<OperationAppError> for instrukt_core::github::AppError {
    fn from(error: OperationAppError) -> Self {
        error.0
    }
}

pub(super) fn classify_for_gate<T>(error: GitHubError) -> instrukt_outside::Tried<T, GitHubError> {
    if !error.is_temporary_unavailability() {
        return instrukt_outside::Tried::Defect(error);
    }
    match &error {
        GitHubError::RateLimited { until }
        | GitHubError::App(instrukt_core::github::AppError::RateLimited { until }) => {
            instrukt_outside::Tried::Unavailable(
                instrukt_outside::Unavailable {
                    reason: instrukt_outside::Reason::RateLimited,
                    extent: instrukt_outside::Extent::Scope,
                    named: until.map(instrukt_outside::Named::At),
                },
                error,
            )
        }
        GitHubError::Unreachable(msg) | GitHubError::TransportInterrupted(msg) => {
            instrukt_outside::Tried::Unavailable(
                instrukt_outside::Unavailable {
                    reason: if msg.contains("timed out") {
                        instrukt_outside::Reason::TimedOut
                    } else {
                        instrukt_outside::Reason::Unreachable
                    },
                    extent: instrukt_outside::Extent::Scope,
                    named: None,
                },
                error,
            )
        }
        GitHubError::App(instrukt_core::github::AppError::Unreachable) => {
            instrukt_outside::Tried::Unavailable(
                instrukt_outside::Unavailable {
                    reason: instrukt_outside::Reason::Unreachable,
                    extent: instrukt_outside::Extent::Scope,
                    named: None,
                },
                error,
            )
        }
        GitHubError::Status { status, .. } if *status >= 500 => {
            instrukt_outside::Tried::Unavailable(
                instrukt_outside::Unavailable {
                    reason: instrukt_outside::Reason::Unavailable {
                        status: Some(*status),
                    },
                    extent: instrukt_outside::Extent::Scope,
                    named: None,
                },
                error,
            )
        }
        _ => instrukt_outside::Tried::Defect(error),
    }
}

fn transport_error(reached_wire: bool, message: String) -> GitHubError {
    if reached_wire {
        GitHubError::TransportInterrupted(message)
    } else {
        GitHubError::Unreachable(message)
    }
}

pub(super) fn map_octocrab_error(
    err: octocrab::Error,
    method: &'static str,
    path: &str,
    now: Timestamp,
    token: &str,
) -> GitHubError {
    match err {
        octocrab::Error::GitHub { source, .. } => {
            let status = source.status_code.as_u16();
            let empty = http::HeaderMap::new();
            let headers = source.headers.as_ref().unwrap_or(&empty);
            if let Some(until) = judge_rate_limit(status, headers, now) {
                return GitHubError::RateLimited { until };
            }
            match status {
                401 => GitHubError::Unauthorized { status },
                404 => GitHubError::NotFound {
                    path: path.to_owned(),
                },
                400 | 422 => GitHubError::Invalid {
                    method,
                    path: path.to_owned(),
                    status,
                    detail: redact(&validation_detail(&source), token),
                },
                _ => GitHubError::Status {
                    method,
                    path: path.to_owned(),
                    status,
                    message: redact(&source.message, token),
                },
            }
        }
        octocrab::Error::Serde { source, .. } => GitHubError::Decode {
            path: path.to_owned(),
            message: source.to_string(),
        },
        octocrab::Error::Json { source, .. } => GitHubError::Decode {
            path: path.to_owned(),
            message: source.to_string(),
        },
        octocrab::Error::InvalidUtf8 { source, .. } => GitHubError::Decode {
            path: path.to_owned(),
            message: source.to_string(),
        },
        octocrab::Error::Reqwest { source, .. } => {
            let reached_wire = instrukt_outside::http::reqwest_error_reached_wire(&source);
            let message = if source.is_timeout() {
                "request timed out".to_owned()
            } else {
                redact(&source.without_url().to_string(), token)
            };
            transport_error(reached_wire, message)
        }
        octocrab::Error::Service { source, .. } => match source.downcast::<octocrab::Error>() {
            Ok(inner) => map_octocrab_error(*inner, method, path, now, token),
            Err(source) => {
                let mut current: Option<&(dyn std::error::Error + 'static)> = Some(source.as_ref());
                while let Some(err) = current {
                    if let Some(octocrab::Error::Reqwest {
                        source: req_err, ..
                    }) = err.downcast_ref::<octocrab::Error>()
                    {
                        let reached_wire =
                            instrukt_outside::http::reqwest_error_reached_wire(req_err);
                        let message = if req_err.is_timeout() {
                            "request timed out".to_owned()
                        } else {
                            let mut message = req_err.to_string();
                            if let Some(url) = req_err.url() {
                                message = message.replace(
                                    url.as_str(),
                                    &instrukt_outside::http::redact_url(url.as_str()),
                                );
                            }
                            redact(&message, token)
                        };
                        return transport_error(reached_wire, message);
                    }
                    current = err.source();
                }
                transport_error(
                    instrukt_outside::http::error_chain_reached_wire(source.as_ref()),
                    redact(&source.to_string(), token),
                )
            }
        },
        other => transport_error(
            instrukt_runner::github::octocrab_error_reached_wire(&other),
            redact(&other.to_string(), token),
        ),
    }
}

fn validation_detail(source: &octocrab::GitHubError) -> String {
    let mut detail = if source.message.is_empty() {
        "no message".to_owned()
    } else {
        source.message.clone()
    };
    let errors: Vec<String> = source
        .errors
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter_map(|error| match error {
            Value::String(text) if !text.is_empty() => Some(text.clone()),
            Value::String(_) => None,
            error => {
                let field = [error["resource"].as_str(), error["field"].as_str()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(".");
                let said = error["message"]
                    .as_str()
                    .or_else(|| error["code"].as_str())
                    .unwrap_or_default();
                match (field.is_empty(), said.is_empty()) {
                    (false, false) => Some(format!("{field}: {said}")),
                    (false, true) => Some(field),
                    (true, false) => Some(said.to_owned()),
                    (true, true) => None,
                }
            }
        })
        .collect();
    if !errors.is_empty() {
        detail.push_str(&format!(" ({})", errors.join("; ")));
    }
    if let Some(url) = &source.documentation_url {
        detail.push_str(&format!("; see {url}"));
    }
    detail
}

/// Classifies an HTTP status + headers via [`instrukt_outside::http::judge_response`]
/// with GitHub's rate-limit rule (`429`, or `403` with `x-ratelimit-remaining: 0`
/// or `retry-after`). Returns `Some(until)` when the response is throttled.
pub(super) fn judge_rate_limit(
    status: u16,
    headers: &http::HeaderMap,
    received: Timestamp,
) -> Option<Option<Timestamp>> {
    let rule = |answer: &instrukt_outside::http::HttpAnswer<'_>| match *answer {
        instrukt_outside::http::HttpAnswer::Response {
            status,
            headers,
            received_at,
            ..
        } if Limits::read(headers).refusal_throttles(status) => {
            Some(instrukt_outside::Unavailable {
                reason: instrukt_outside::Reason::RateLimited,
                extent: instrukt_outside::Extent::Scope,
                named: Limits::read(headers)
                    .until(received_at)
                    .map(instrukt_outside::Named::At),
            })
        }
        _ => None,
    };
    let settings = instrukt_outside::Settings {
        rules: &[&rule],
        ..Default::default()
    };
    match instrukt_outside::http::judge_response(status, headers, received, None, &settings) {
        instrukt_outside::http::Judgment::Unavailable(instrukt_outside::Unavailable {
            reason: instrukt_outside::Reason::RateLimited,
            named,
            ..
        }) => Some(match named {
            Some(instrukt_outside::Named::At(at)) => Some(at),
            _ => None,
        }),
        _ => None,
    }
}

/// GitHub's rate-limit header view used by GraphQL error classification and
/// sibling work modules; delegates `Retry-After` parsing to
/// [`instrukt_outside::http::retry_after`].
#[derive(Debug, Clone, Default)]
pub(super) struct Limits(http::HeaderMap);

impl Limits {
    pub(super) fn read(headers: &http::HeaderMap) -> Self {
        Self(headers.clone())
    }

    fn remaining_zero(&self) -> bool {
        self.0
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            == Some("0")
    }

    fn signalled(&self) -> bool {
        self.remaining_zero() || self.0.contains_key(http::header::RETRY_AFTER)
    }

    pub(super) fn refusal_throttles(&self, status: u16) -> bool {
        status == 429 || (status == 403 && self.signalled())
    }

    pub(super) fn until(&self, received: Timestamp) -> Option<Timestamp> {
        self.deadline(received, None)
    }

    fn deadline(&self, received: Timestamp, unnamed_delay: Option<i64>) -> Option<Timestamp> {
        let whole = received.as_second() + i64::from(received.subsec_nanosecond() > 0);
        let add = |secs: i64| {
            whole
                .checked_add(secs)
                .and_then(|s| Timestamp::from_second(s).ok())
        };
        let delay = match instrukt_outside::http::retry_after(&self.0, received) {
            Some(instrukt_outside::Named::At(at)) => Some(at),
            Some(instrukt_outside::Named::After { delay, .. }) => {
                i64::try_from(delay.as_secs()).ok().and_then(add)
            }
            None => unnamed_delay.and_then(add),
        };
        let reset = self
            .0
            .get("x-ratelimit-reset")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<i64>().ok())
            .and_then(|s| Timestamp::from_second(s).ok());
        if self.remaining_zero() {
            delay.max(reset)
        } else {
            delay.or(reset)
        }
    }
}

/// Classifies a GraphQL answer with non-empty `errors`: secondary rate limit,
/// quota/typed `RATE_LIMITED`, all-`FORBIDDEN` refusal, all-`NOT_FOUND`
/// absence, or ordinary status.
pub(super) fn graphql_failure(
    errors: &[Value],
    status: u16,
    limits: &Limits,
    now: Timestamp,
    credential: &str,
) -> GitHubError {
    let typed = |entry: &Value, kind: &str| entry["type"].as_str() == Some(kind);
    let is_secondary = |entry: &Value| {
        entry["message"]
            .as_str()
            .is_some_and(|m| m.to_ascii_lowercase().contains("secondary rate"))
    };
    if errors.iter().any(is_secondary) {
        return GitHubError::RateLimited {
            until: limits.deadline(now, Some(SECONDARY_WAIT_SECONDS)),
        };
    }
    if limits.signalled() || errors.iter().any(|e| typed(e, "RATE_LIMITED")) {
        return GitHubError::RateLimited {
            until: limits.until(now),
        };
    }
    let message = redact(
        &errors
            .iter()
            .filter_map(|e| e["message"].as_str())
            .collect::<Vec<_>>()
            .join("; "),
        credential,
    );
    if errors.iter().all(|e| typed(e, "FORBIDDEN")) {
        return GitHubError::Refused { status, message };
    }
    if errors.iter().all(|e| typed(e, "NOT_FOUND")) {
        return GitHubError::Unresolved { status, message };
    }
    GitHubError::Status {
        method: "POST",
        path: "/graphql".to_owned(),
        status,
        message,
    }
}

fn redact(text: &str, token: &str) -> String {
    if token.is_empty() {
        text.to_owned()
    } else {
        text.replace(token, "<credential>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_wire_transport_error_maps_to_unreachable_known_not_written() {
        let pre_wire = transport_error(false, "connect refused".into());
        assert!(matches!(pre_wire, GitHubError::Unreachable(_)));
        assert!(!pre_wire.write_outcome_unknown());
        assert!(pre_wire.is_transport());
    }

    #[test]
    fn post_send_transport_error_maps_to_interrupted_outcome_unknown() {
        let post_send = transport_error(true, "connection closed".into());
        assert!(matches!(post_send, GitHubError::TransportInterrupted(_)));
        assert!(post_send.write_outcome_unknown());
        assert!(post_send.is_transport());
    }
}
