//! Outside-gate classification, endpoint validation, and strict bot-token
//! redaction for Telegram Bot API calls.

use std::time::Duration;

use ::http::HeaderMap;
use instrukt_connector::{CallMode, ConnectorError};
use instrukt_outside::http::{self, HttpAnswer, Judgment, TransportFailure};
use instrukt_outside::{
    CallKey, CallMeter, Extent, Gate, Key, Named, Reason, Settings, Tried, Unavailable, Wait,
};
use jiff::Timestamp;
use url::Url;

use crate::_declaration::TELEGRAM;

/// Shared logging target matching sibling connectors.
pub(crate) const LOG_TARGET: &str = "instrukt_runner::connectors";

/// Optional environment variable pointing Telegram Bot API calls to a local
/// loopback stand-in during tests. Non-loopback values are refused.
pub const API_URL_SETTING: &str = "INSTRUKT_TELEGRAM_API_URL";

/// Production Telegram Bot API origin.
const TELEGRAM_API_ORIGIN: &str = "https://api.telegram.org";

/// Errors produced by Telegram Bot API calls. All messages are constructed from
/// controlled categories and never embed bot tokens, raw request URLs, or raw
/// provider response bodies.
#[derive(Debug, thiserror::Error)]
pub enum TelegramError {
    /// A Telegram Bot API failure naming the method and a controlled cause.
    #[error("Telegram {method}: {cause}")]
    Api { method: String, cause: String },
    /// The outside gate answered with a wait for this method or bot scope.
    #[error("{}; {wait}", unavailable_cause(method, cause.as_deref()))]
    Unavailable {
        method: String,
        cause: Option<String>,
        wait: Wait,
    },
    /// Telegram explicitly confirmed the recipient blocked the bot or
    /// deactivated their account (`HTTP 403` with explicit closure reason).
    #[error("Telegram {method}: {cause}")]
    ChannelClosed { method: String, cause: String },
    /// Telegram rejected `parse_mode: "HTML"` entity markup on `sendMessage`.
    #[error("Telegram {method}: {cause}")]
    MarkupRejected { method: String, cause: String },
    /// Invalid or non-loopback `INSTRUKT_TELEGRAM_API_URL` override.
    #[error(
        "`{API_URL_SETTING}` may only name a loopback address (http://127.0.0.1, http://localhost or http://[::1]) without credentials; unset it to reach Telegram"
    )]
    Endpoint,
}

fn unavailable_cause(method: &str, cause: Option<&str>) -> String {
    match cause {
        Some(cause) => format!("Telegram {method}: {cause}"),
        None => format!("Telegram {method}"),
    }
}

impl From<TelegramError> for ConnectorError {
    fn from(error: TelegramError) -> Self {
        match error {
            TelegramError::Unavailable {
                method,
                cause,
                wait,
            } => ConnectorError::waiting(unavailable_cause(&method, cause.as_deref()), wait),
            other => ConnectorError::new(other.to_string()),
        }
    }
}

/// Outside-gate key scoped to one company's named Telegram bot.
pub(crate) fn token_key(company: &str, connector: &str) -> Key {
    Key::new(TELEGRAM, [company, connector])
}

/// Outside-gate key for one Telegram Bot API method within a bot's scope.
pub(crate) fn method_key(company: &str, connector: &str, method: &str) -> Key {
    token_key(company, connector).item(method)
}

/// Outside-call meter key for one company's named Telegram connector.
pub(crate) fn call_key(caller: &str, company: &str, connector: &str) -> CallKey {
    CallKey::new(TELEGRAM, format!("{company}/{connector}"), caller)
}

/// Validates that a bot token contains no URL delimiters, whitespace, or
/// control characters so constructing `/bot<token>/<method>` cannot inject
/// paths, userinfo, queries, or fragments.
pub(crate) fn validate_bot_token(token: &str) -> Result<&str, ConnectorError> {
    let trimmed = token.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '?' | '#' | '@')
        })
    {
        return Err(ConnectorError::new(
            "Telegram bot_token is empty or contains invalid characters",
        ));
    }
    Ok(trimmed)
}

/// Defensive scrubber that removes `bot_token` and any `/bot<segment>/` token
/// path segment from diagnostic strings.
pub(crate) fn scrub_secret(text: &str, bot_token: &str) -> String {
    let mut scrubbed = if !bot_token.is_empty() {
        text.replace(bot_token, "<redacted>")
    } else {
        text.to_owned()
    };
    while let Some(pos) = scrubbed.find("/bot") {
        let after = pos + 4;
        let rest = &scrubbed[after..];
        let end_rel = rest
            .find(['/', '?', '#', ' ', '\t', '\n', '\r', '"', '\''])
            .unwrap_or(rest.len());
        if end_rel == 0 || &rest[..end_rel] == "<redacted>" {
            break;
        }
        let mut next = String::with_capacity(scrubbed.len());
        next.push_str(&scrubbed[..after]);
        next.push_str("<redacted>");
        next.push_str(&rest[end_rel..]);
        scrubbed = next;
    }
    scrubbed
}

fn is_loopback_url(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Process-scoped Telegram Bot API endpoint, outside gate, call meter, and
/// execution mode.
#[derive(Debug, Clone)]
pub struct TelegramEndpoint {
    pub(crate) gate: Gate,
    pub(crate) meter: CallMeter,
    pub(crate) caller: String,
    pub(crate) mode: CallMode,
    api_base: String,
    local: bool,
}

impl TelegramEndpoint {
    /// Construct for production (`https://api.telegram.org`) or a validated
    /// loopback test stand-in from `INSTRUKT_TELEGRAM_API_URL`, using default
    /// long-lived metering settings.
    pub fn from_lookup(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
    ) -> Result<Self, TelegramError> {
        Self::from_lookup_metered(
            lookup,
            gate,
            CallMeter::new(),
            "connector.telegram",
            CallMode::LongLived,
        )
    }

    /// Construct with the host's outside gate, call meter, caller identity, and
    /// execution mode.
    pub fn from_lookup_metered(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
        meter: CallMeter,
        caller: &str,
        mode: CallMode,
    ) -> Result<Self, TelegramError> {
        match lookup(API_URL_SETTING)
            .as_deref()
            .map(str::trim)
            .filter(|raw| !raw.is_empty())
        {
            None => Ok(Self {
                gate,
                meter,
                caller: caller.to_owned(),
                mode,
                api_base: TELEGRAM_API_ORIGIN.to_owned(),
                local: false,
            }),
            Some(raw) => {
                let parsed = Url::parse(raw).map_err(|_| TelegramError::Endpoint)?;
                if !matches!(parsed.scheme(), "http" | "https")
                    || !is_loopback_url(&parsed)
                    || !parsed.username().is_empty()
                    || parsed.password().is_some()
                    || parsed.query().is_some()
                    || parsed.fragment().is_some()
                {
                    return Err(TelegramError::Endpoint);
                }
                Ok(Self {
                    gate,
                    meter,
                    caller: caller.to_owned(),
                    mode,
                    api_base: raw.trim_end_matches('/').to_owned(),
                    local: true,
                })
            }
        }
    }

    /// Whether this endpoint targets a loopback test stand-in.
    pub fn is_local(&self) -> bool {
        self.local
    }

    /// Build the Bot API endpoint URL `{base}/bot{token}/{method}`.
    pub(crate) fn method_url(&self, bot_token: &str, method: &str) -> Result<Url, TelegramError> {
        let raw = format!("{}/bot{bot_token}/{method}", self.api_base);
        Url::parse(&raw).map_err(|_| TelegramError::Api {
            method: method.to_owned(),
            cause: "invalid Telegram API endpoint".to_owned(),
        })
    }

    /// Build the Bot API file download URL `{base}/file/bot{token}/{file_path}`
    /// after `file_path` has already passed strict relative-path validation.
    pub(crate) fn file_url(&self, bot_token: &str, file_path: &str) -> Result<Url, TelegramError> {
        let raw = format!("{}/file/bot{bot_token}/{file_path}", self.api_base);
        let parsed = Url::parse(&raw).map_err(|_| TelegramError::Api {
            method: "file.download".to_owned(),
            cause: "invalid Telegram file endpoint".to_owned(),
        })?;
        if !self.local
            && (parsed.scheme() != "https" || parsed.host_str() != Some("api.telegram.org"))
        {
            return Err(TelegramError::Api {
                method: "file.download".to_owned(),
                cause: "Telegram file URL escaped api.telegram.org".to_owned(),
            });
        }
        Ok(parsed)
    }
}

/// Classify a `reqwest::Error` without exposing request URLs or tokens.
pub(crate) fn classify_reqwest_error<T>(
    method: &str,
    error: reqwest::Error,
) -> Tried<T, TelegramError> {
    let scrubbed = error.without_url();
    let (failure, cause) = if scrubbed.is_timeout() {
        (TransportFailure::TimedOut, "request timed out")
    } else if scrubbed.is_connect() {
        (TransportFailure::Unreachable, "Telegram connection failed")
    } else if scrubbed.is_request() || scrubbed.is_body() {
        (TransportFailure::Unreachable, "Telegram transport error")
    } else {
        (TransportFailure::Other, "Telegram HTTP client error")
    };
    let judgment = http::judge(&HttpAnswer::Transport(failure), &Settings::default());
    let api_error = TelegramError::Api {
        method: method.to_owned(),
        cause: cause.to_owned(),
    };
    match judgment {
        Judgment::Unavailable(wait) => Tried::Unavailable(wait, api_error),
        Judgment::Defect | Judgment::Success => Tried::Defect(api_error),
    }
}

/// Whether Telegram's `403` description explicitly states that the recipient
/// blocked the bot or deactivated their account.
pub(crate) fn closed_channel_reason(description: Option<&str>) -> Option<&'static str> {
    let lower = description?.to_ascii_lowercase();
    if lower.contains("blocked by the user") {
        Some("recipient blocked the bot")
    } else if lower.contains("user is deactivated") {
        Some("recipient account is deactivated")
    } else {
        None
    }
}

/// Whether Telegram's `400` description explicitly indicates HTML entity
/// parsing rejection.
pub(crate) fn is_markup_parse_rejection(description: Option<&str>) -> bool {
    description.is_some_and(|desc| desc.to_ascii_lowercase().contains("can't parse entities"))
}

/// Whether Telegram's `400` description indicates the file exceeds Bot API's
/// download size limit.
pub(crate) fn is_file_too_big(description: Option<&str>) -> bool {
    description.is_some_and(|desc| desc.to_ascii_lowercase().contains("file is too big"))
}

/// Classify a non-success Telegram Bot API response into an outside-gate
/// [`Tried`] result, never leaking tokens or raw provider bodies.
pub(crate) fn classify_api_failure<T>(
    method: &str,
    status: u16,
    headers: &HeaderMap,
    received_at: Timestamp,
    description: Option<&str>,
    retry_after_secs: Option<u64>,
) -> Tried<T, TelegramError> {
    if status == 429 {
        let named = retry_after_secs
            .map(|secs| Named::After {
                delay: Duration::from_secs(secs),
                received_at,
            })
            .or_else(|| http::retry_after(headers, received_at));
        let wait = Unavailable {
            reason: Reason::RateLimited,
            extent: Extent::Key,
            named,
        };
        return Tried::Unavailable(
            wait,
            TelegramError::Api {
                method: method.to_owned(),
                cause: "rate limited (HTTP 429)".to_owned(),
            },
        );
    }

    if status == 401 {
        let wait = Unavailable {
            reason: Reason::Refused,
            extent: Extent::Scope,
            named: http::retry_after(headers, received_at),
        };
        return Tried::Unavailable(
            wait,
            TelegramError::Api {
                method: method.to_owned(),
                cause: "bot token rejected (HTTP 401)".to_owned(),
            },
        );
    }

    if status == 404 {
        let wait = Unavailable {
            reason: Reason::Refused,
            extent: Extent::Scope,
            named: http::retry_after(headers, received_at),
        };
        return Tried::Unavailable(
            wait,
            TelegramError::Api {
                method: method.to_owned(),
                cause: "bot token or method rejected (HTTP 404)".to_owned(),
            },
        );
    }

    if status == 409 {
        let wait = Unavailable {
            reason: Reason::Refused,
            extent: Extent::Key,
            named: http::retry_after(headers, received_at),
        };
        return Tried::Unavailable(
            wait,
            TelegramError::Api {
                method: method.to_owned(),
                cause: "polling conflict (HTTP 409): another consumer or webhook is active for this bot"
                    .to_owned(),
            },
        );
    }

    if status == 403 && method == "sendMessage" {
        if let Some(reason) = closed_channel_reason(description) {
            return Tried::Defect(TelegramError::ChannelClosed {
                method: method.to_owned(),
                cause: reason.to_owned(),
            });
        }
        return Tried::Defect(TelegramError::Api {
            method: method.to_owned(),
            cause: "Telegram refused message delivery (HTTP 403)".to_owned(),
        });
    }

    if status == 400 && method == "sendMessage" && is_markup_parse_rejection(description) {
        return Tried::Defect(TelegramError::MarkupRejected {
            method: method.to_owned(),
            cause: "Telegram rejected HTML entities".to_owned(),
        });
    }

    let judgment = http::judge_response(status, headers, received_at, None, &Settings::default());
    let cause = format!("HTTP {status}");
    let api_error = TelegramError::Api {
        method: method.to_owned(),
        cause,
    };
    match judgment {
        Judgment::Unavailable(wait) => Tried::Unavailable(wait, api_error),
        Judgment::Defect | Judgment::Success => Tried::Defect(api_error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_rejects_non_loopback_and_credentials() {
        let gate = Gate::new(
            std::sync::Arc::new(Timestamp::now),
            std::sync::Arc::new(std::time::Instant::now),
            instrukt_outside::Report::to(|_| {}),
        );
        for bad in [
            "https://example.com",
            "http://192.168.1.5:8080",
            "http://user:pass@127.0.0.1:8080",
            "http://127.0.0.1:8080?x=1",
            "ftp://127.0.0.1:8080",
        ] {
            let lookup = |k: &str| (k == API_URL_SETTING).then(|| bad.to_owned());
            assert!(
                TelegramEndpoint::from_lookup(&lookup, gate.clone()).is_err(),
                "expected rejection for {bad}"
            );
        }
        for good in [
            "http://127.0.0.1:8080",
            "http://localhost:9000/",
            "http://[::1]:8081",
        ] {
            let lookup = |k: &str| (k == API_URL_SETTING).then(|| good.to_owned());
            let ep = TelegramEndpoint::from_lookup(&lookup, gate.clone()).expect("valid loopback");
            assert!(ep.is_local());
        }
    }

    #[test]
    fn closed_channel_matches_only_explicit_blocked_or_deactivated() {
        assert_eq!(
            closed_channel_reason(Some("Forbidden: bot was blocked by the user")),
            Some("recipient blocked the bot")
        );
        assert_eq!(
            closed_channel_reason(Some("Forbidden: user is deactivated")),
            Some("recipient account is deactivated")
        );
        assert_eq!(
            closed_channel_reason(Some(
                "Forbidden: bot can't initiate conversation with a user"
            )),
            None
        );
        assert_eq!(closed_channel_reason(Some("Forbidden")), None);
        assert_eq!(closed_channel_reason(None), None);
    }

    #[test]
    fn scrub_secret_removes_token_and_bot_path_segments() {
        let tok = "123456:SECRET_TOKEN_ABC";
        let raw = format!("GET https://api.telegram.org/bot{tok}/getUpdates failed ({tok})");
        let clean = scrub_secret(&raw, tok);
        assert!(!clean.contains(tok));
        assert!(!clean.contains("SECRET_TOKEN_ABC"));
        assert!(clean.contains("/bot<redacted>/getUpdates"));
    }
}
