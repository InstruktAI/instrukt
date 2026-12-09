//! The HTTP adapter: what an answer or a transport failure means, after the
//! part's service rules, and the moment `Retry-After` names.
use std::io;
use std::sync::OnceLock;
use std::time::Duration;

use http::HeaderMap;
use http::header::RETRY_AFTER;
use jiff::Timestamp;

use crate::_gate::Settings;
use crate::_judgment::{Extent, Named, Reason, Unavailable};
use crate::_meter::{CallKey, CallMeter, ChargeRule};

/// Configuration for the workspace-shared `reqwest::Client` builder.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub user_agent: String,
    pub follow_redirects: bool,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
            user_agent: "instrukt".to_owned(),
            follow_redirects: true,
        }
    }
}

/// Installs the workspace's `rustls` `ring` crypto provider once so mixed
/// transitive crate features (`ring` + `aws-lc-rs`) never panic when a TLS
/// client initializes.
pub fn ensure_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

const INVALID_URL_PLACEHOLDER: &str = "<invalid-url>";

/// Returns a credential-safe `scheme://host[:port]/path` display form of `url`
/// so userinfo, query parameters, and fragments never leak into diagnostics.
pub fn redact_url(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => {
            let mut safe = format!("{}://{}", parsed.scheme(), parsed.host_str().unwrap_or(""));
            if let Some(port) = parsed.port() {
                safe.push_str(&format!(":{port}"));
            }
            safe.push_str(parsed.path());
            safe
        }
        Err(_) => INVALID_URL_PLACEHOLDER.to_owned(),
    }
}

/// Extracts origin-only (`scheme://host[:port]`) scope from `url` so paths,
/// userinfo, queries, and fragments never appear in outside-call standing.
pub fn origin_scope(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => match parsed.host_str() {
            Some(host) => match parsed.port() {
                Some(port) => format!("{}://{host}:{port}", parsed.scheme()),
                None => format!("{}://{host}", parsed.scheme()),
            },
            None => redact_url(url),
        },
        Err(_) => redact_url(url),
    }
}

/// Scrubs URL credentials/queries/fragments and common GitHub bearer tokens
/// from diagnostic text without imposing any length truncation.
pub fn redact_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, word) in text.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let trimmed = word
            .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\''));
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            let safe = redact_url(trimmed);
            out.push_str(&word.replace(trimmed, &safe));
        } else if trimmed.starts_with("ghp_")
            || trimmed.starts_with("gho_")
            || trimmed.starts_with("ghs_")
            || trimmed.starts_with("github_pat_")
        {
            out.push_str("<redacted>");
        } else {
            out.push_str(word);
        }
    }
    out
}

/// Failure while streaming a bounded HTTP response body.
#[derive(Debug, thiserror::Error)]
pub enum BodyReadError {
    /// Transport error while streaming chunks (URL already scrubbed).
    #[error("unreadable HTTP body: {0}")]
    Transport(reqwest::Error),
    /// Response body exceeded `max_bytes` before completing.
    #[error("HTTP response body exceeds {max_bytes} bytes")]
    TooLarge { max_bytes: usize },
}

/// Reads a `reqwest::Response` body up to `max_bytes`, failing before
/// buffering unbounded payloads.
pub async fn read_bounded_body(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, BodyReadError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| BodyReadError::Transport(error.without_url()))?
    {
        if chunk.len() > max_bytes.saturating_sub(body.len()) {
            return Err(BodyReadError::TooLarge { max_bytes });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

static SHARED_NO_REDIRECT_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

/// Builds a `reqwest::Client` with the workspace's shared timeouts, User-Agent,
/// TLS (`rustls`), and redirect policy.
pub fn build_client(config: &ClientConfig) -> Result<reqwest::Client, reqwest::Error> {
    ensure_crypto_provider();
    let mut builder = reqwest::Client::builder()
        .connect_timeout(config.connect_timeout)
        .timeout(config.request_timeout)
        .user_agent(config.user_agent.as_str());
    if !config.follow_redirects {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    builder.build()
}

/// Returns a process-wide cached `reqwest::Client` with workspace defaults and
/// redirects disabled so middleware-layer redirect and auth-header policies
/// remain authoritative.
pub fn shared_no_redirect_client() -> io::Result<reqwest::Client> {
    match SHARED_NO_REDIRECT_CLIENT.get_or_init(|| {
        build_client(&ClientConfig {
            follow_redirects: false,
            ..ClientConfig::default()
        })
        .map_err(|error| error.to_string())
    }) {
        Ok(client) => Ok(client.clone()),
        Err(message) => Err(io::Error::other(format!(
            "cannot build shared HTTP client: {message}"
        ))),
    }
}

/// Whether a `reqwest::Error` indicates the request could have reached the
/// wire rather than failing during request building or connection setup.
pub fn reqwest_error_reached_wire(error: &reqwest::Error) -> bool {
    !(error.is_builder() || error.is_connect())
}

/// Like [`reqwest_error_reached_wire`] for SDK-wrapped error chains
/// (`aws-smithy-http-client`, `octocrab`, `slack-morphism`): walks `source()`
/// using typed dependency error APIs to exclude request-building and
/// connection-establishment failures (URI/URL parse, header validation,
/// `reqwest` builder/connect, and `hyper_util::client::legacy::Error::is_connect`)
/// so only attempts that could have left this process count.
pub fn error_chain_reached_wire(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(cur) = current {
        if let Some(req_err) = cur.downcast_ref::<reqwest::Error>() {
            return reqwest_error_reached_wire(req_err);
        }
        if let Some(hyper_err) = cur.downcast_ref::<hyper_util::client::legacy::Error>() {
            return !hyper_err.is_connect();
        }
        if cur.is::<url::ParseError>()
            || cur.is::<http::Error>()
            || cur.is::<http::uri::InvalidUri>()
            || cur.is::<http::header::InvalidHeaderValue>()
        {
            return false;
        }
        current = cur.source();
    }
    true
}

/// Whether an [`octocrab::Error`] indicates the request could have reached the
/// wire rather than failing while building the request, authenticating locally,
/// or opening the transport connection.
pub fn octocrab_error_reached_wire(error: &octocrab::Error) -> bool {
    match error {
        octocrab::Error::JWT { .. }
        | octocrab::Error::UriParse { .. }
        | octocrab::Error::Uri { .. }
        | octocrab::Error::Installation { .. }
        | octocrab::Error::InstallationTokenInvalidAuth { .. }
        | octocrab::Error::InvalidHeaderValue { .. }
        | octocrab::Error::Http { .. }
        | octocrab::Error::Encoder { .. } => false,
        octocrab::Error::Reqwest { source, .. } => reqwest_error_reached_wire(source),
        octocrab::Error::Service { source, .. } => error_chain_reached_wire(source.as_ref()),
        _ => true,
    }
}

/// Sends a `reqwest::RequestBuilder` and records the HTTP response (or
/// post-send transport failure) into `meter`. Request-building and pre-wire
/// connection errors are not counted.
pub async fn send_metered(
    request: reqwest::RequestBuilder,
    meter: &CallMeter,
    key: &CallKey,
    rule: ChargeRule,
) -> Result<reqwest::Response, reqwest::Error> {
    match request.send().await {
        Ok(response) => {
            meter.record_http_response(
                key,
                rule,
                response.status().as_u16(),
                response.headers(),
                meter.now(),
            );
            Ok(response)
        }
        Err(error) => {
            if reqwest_error_reached_wire(&error) {
                meter.record_transport_failure(key, meter.now());
            }
            Err(error)
        }
    }
}

/// Executes a `reqwest::Request` through `client` and records the HTTP
/// response (or post-send transport failure) into `meter`. Request-building and
/// pre-wire connection errors are not counted.
pub async fn execute_metered(
    client: &reqwest::Client,
    request: reqwest::Request,
    meter: &CallMeter,
    key: &CallKey,
    rule: ChargeRule,
) -> Result<reqwest::Response, reqwest::Error> {
    match client.execute(request).await {
        Ok(response) => {
            meter.record_http_response(
                key,
                rule,
                response.status().as_u16(),
                response.headers(),
                meter.now(),
            );
            Ok(response)
        }
        Err(error) => {
            if reqwest_error_reached_wire(&error) {
                meter.record_transport_failure(key, meter.now());
            }
            Err(error)
        }
    }
}

/// Classifies a `reqwest::Error` directly through the outside gate's HTTP rules.
pub fn judge_reqwest_error(error: &reqwest::Error, settings: &Settings<'_>) -> Judgment {
    judge(
        &HttpAnswer::Transport(TransportFailure::from_reqwest(error)),
        settings,
    )
}

/// Classifies an HTTP status and headers directly through the outside gate's HTTP rules.
pub fn judge_response(
    status: u16,
    headers: &HeaderMap,
    received_at: Timestamp,
    code: Option<&str>,
    settings: &Settings<'_>,
) -> Judgment {
    judge(
        &HttpAnswer::Response {
            status,
            headers,
            received_at,
            code,
        },
        settings,
    )
}

/// A client-agnostic HTTP transport failure brought to the outside gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportFailure {
    /// Name not resolved, connection refused/reset, or no connection opened.
    Unreachable,
    /// Timed out connecting, waiting for headers, or reading the body.
    TimedOut,
    /// Any other client error (bad URI, TLS/config error, body decode): defect.
    Other,
}

impl TransportFailure {
    /// Classifies a `reqwest` client error for the outside gate.
    pub fn from_reqwest(error: &reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::TimedOut
        } else if error.is_connect() || error.is_request() || error.is_body() {
            Self::Unreachable
        } else {
            Self::Other
        }
    }

    /// Classifies a `std::io::Error` from a transport socket or stream.
    pub fn from_io(error: &std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => Self::TimedOut,
            _ => Self::Unreachable,
        }
    }
}

/// One HTTP outcome as the part's client gave it.
#[derive(Debug, Clone, Copy)]
pub enum HttpAnswer<'a> {
    /// No answer: the client failed before or while reading it.
    Transport(TransportFailure),
    /// An answer. `code` is the service's own error code, which the part read
    /// from the body; the gate reads no body.
    Response {
        status: u16,
        headers: &'a HeaderMap,
        /// The host's clock when the answer was received.
        received_at: Timestamp,
        code: Option<&'a str>,
    },
}

/// A part's service rule: whether an answer is temporarily unavailable beyond
/// HTTP's own rules, its reason and its extent; `None` leaves the answer to
/// the next rule and then to the table.
pub type Rule<'a> = dyn Fn(&HttpAnswer<'_>) -> Option<Unavailable> + Send + Sync + 'a;

/// What an HTTP outcome is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judgment {
    Success,
    Unavailable(Unavailable),
    Defect,
}

/// The judgment of `answer`: the part's service rules first, then HTTP's
/// status semantics. `Retry-After` sets the moment of every temporary answer
/// unless a rule named its own.
pub fn judge(answer: &HttpAnswer<'_>, settings: &Settings<'_>) -> Judgment {
    let named = || match answer {
        HttpAnswer::Response {
            headers,
            received_at,
            ..
        } => retry_after(headers, *received_at),
        HttpAnswer::Transport(_) => None,
    };
    if let Some(mut unavailable) = settings.rules.iter().find_map(|rule| rule(answer)) {
        unavailable.named = unavailable.named.or_else(named);
        return Judgment::Unavailable(unavailable);
    }
    let unavailable = |reason, extent| {
        Judgment::Unavailable(Unavailable {
            reason,
            extent,
            named: named(),
        })
    };
    match answer {
        HttpAnswer::Transport(failure) => match transport(*failure) {
            Some(reason) => unavailable(reason, Extent::Scope),
            None => Judgment::Defect,
        },
        HttpAnswer::Response { status, .. } => match status {
            ..400 => Judgment::Success,
            429 => unavailable(Reason::RateLimited, Extent::Key),
            408 | 425 | 500 => unavailable(
                Reason::Unavailable {
                    status: Some(*status),
                },
                Extent::Call,
            ),
            500..600 => unavailable(
                Reason::Unavailable {
                    status: Some(*status),
                },
                Extent::Scope,
            ),
            _ => Judgment::Defect,
        },
    }
}

/// A transport failure that is temporary: no connection, or none that
/// answered in time.
fn transport(failure: TransportFailure) -> Option<Reason> {
    match failure {
        TransportFailure::Unreachable => Some(Reason::Unreachable),
        TransportFailure::TimedOut => Some(Reason::TimedOut),
        TransportFailure::Other => None,
    }
}

/// The moment `Retry-After` names: whole seconds counted from `received_at`,
/// or an HTTP-date in any of the three formats a recipient accepts. An
/// unreadable value is absent.
pub fn retry_after(headers: &HeaderMap, received_at: Timestamp) -> Option<Named> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        let seconds = value.parse::<u64>().unwrap_or(u64::MAX);
        return Some(Named::After {
            delay: Duration::from_secs(seconds),
            received_at,
        });
    }
    let date = httpdate::parse_http_date(value).ok()?;
    Timestamp::try_from(date).ok().map(Named::At)
}

#[cfg(test)]
mod tests {
    use super::{HttpAnswer, Judgment, TransportFailure, judge, retry_after};
    use crate::_gate::Settings;
    use crate::_judgment::{Extent, Named, Reason, Unavailable};
    use http::HeaderMap;
    use jiff::Timestamp;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn now() -> Timestamp {
        "2026-11-20T10:00:00Z".parse().unwrap()
    }

    fn headers(retry: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(retry) = retry {
            headers.insert("retry-after", retry.parse().unwrap());
        }
        headers
    }

    fn status(status: u16, headers: &HeaderMap) -> Judgment {
        judge(
            &HttpAnswer::Response {
                status,
                headers,
                received_at: now(),
                code: None,
            },
            &Settings::default(),
        )
    }

    fn unavailable(reason: Reason, extent: Extent) -> Judgment {
        Judgment::Unavailable(Unavailable {
            reason,
            extent,
            named: None,
        })
    }

    #[test]
    fn an_answer_below_400_is_a_success() {
        assert_eq!(status(200, &headers(None)), Judgment::Success);
    }

    #[test]
    fn a_429_rate_limits_the_key() {
        assert_eq!(
            status(429, &headers(None)),
            unavailable(Reason::RateLimited, Extent::Key)
        );
    }

    #[test]
    fn a_503_makes_the_scope_unavailable() {
        assert_eq!(
            status(503, &headers(None)),
            unavailable(Reason::Unavailable { status: Some(503) }, Extent::Scope)
        );
    }

    #[test]
    fn a_failed_request_holds_only_the_call() {
        assert_eq!(
            status(408, &headers(None)),
            unavailable(Reason::Unavailable { status: Some(408) }, Extent::Call)
        );
    }

    #[test]
    fn another_5xx_makes_the_scope_unavailable() {
        assert_eq!(
            status(502, &headers(None)),
            unavailable(Reason::Unavailable { status: Some(502) }, Extent::Scope)
        );
    }

    #[test]
    fn another_4xx_is_a_defect() {
        assert_eq!(status(404, &headers(None)), Judgment::Defect);
    }

    fn transport(failure: TransportFailure) -> Judgment {
        judge(&HttpAnswer::Transport(failure), &Settings::default())
    }

    #[test]
    fn no_connection_makes_the_scope_unreachable() {
        assert_eq!(
            transport(TransportFailure::Unreachable),
            unavailable(Reason::Unreachable, Extent::Scope)
        );
    }

    #[test]
    fn a_transport_timeout_times_the_scope_out() {
        assert_eq!(
            transport(TransportFailure::from_io(
                &std::io::ErrorKind::TimedOut.into()
            )),
            unavailable(Reason::TimedOut, Extent::Scope)
        );
    }

    #[test]
    fn another_transport_failure_is_a_defect() {
        assert_eq!(transport(TransportFailure::Other), Judgment::Defect);
    }

    #[test]
    fn delay_seconds_count_from_receipt_rounded_up() {
        let named = retry_after(&headers(Some("120")), now()).unwrap();
        assert_eq!(named.moment(), now() + jiff::SignedDuration::from_secs(120));
        let fractional = Named::After {
            delay: Duration::from_millis(1_500),
            received_at: now(),
        };
        assert_eq!(
            fractional.moment(),
            now() + jiff::SignedDuration::from_secs(2)
        );
    }

    #[test]
    fn each_http_date_format_is_read() {
        let at: Timestamp = "1994-11-06T08:49:37Z".parse().unwrap();
        for date in [
            "Sun, 06 Nov 1994 08:49:37 GMT",
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
        ] {
            assert_eq!(
                retry_after(&headers(Some(date)), now()),
                Some(Named::At(at)),
                "{date}"
            );
        }
    }

    #[test]
    fn an_unreadable_retry_after_is_absent() {
        assert_eq!(retry_after(&headers(Some("soon")), now()), None);
        assert_eq!(retry_after(&headers(Some("-5")), now()), None);
        assert_eq!(retry_after(&headers(None), now()), None);
    }

    #[test]
    fn a_huge_retry_after_saturates() {
        let named = retry_after(&headers(Some("99999999999999999999999")), now()).unwrap();
        assert_eq!(named.moment(), Timestamp::MAX);
    }

    #[test]
    fn a_service_rule_comes_before_the_table_and_keeps_retry_after() {
        let limited = |answer: &HttpAnswer<'_>| match answer {
            HttpAnswer::Response {
                code: Some("ratelimited"),
                ..
            } => Some(Unavailable {
                reason: Reason::RateLimited,
                extent: Extent::Key,
                named: None,
            }),
            _ => None,
        };
        let refused = |answer: &HttpAnswer<'_>| match answer {
            HttpAnswer::Response {
                code: Some("invalid_auth"),
                ..
            } => Some(Unavailable {
                reason: Reason::Refused,
                extent: Extent::Scope,
                named: None,
            }),
            _ => None,
        };
        let settings = Settings {
            rules: &[&limited, &refused],
            ..Settings::default()
        };
        let none = headers(None);
        // A 200 the table counts as success is temporary by the rule.
        let answer = |code, headers| HttpAnswer::Response {
            status: 200,
            headers,
            received_at: now(),
            code: Some(code),
        };
        assert_eq!(
            judge(&answer("invalid_auth", &none), &settings),
            unavailable(Reason::Refused, Extent::Scope)
        );
        let retry = headers(Some("30"));
        let limited_429 = HttpAnswer::Response {
            status: 429,
            headers: &retry,
            received_at: now(),
            code: Some("ratelimited"),
        };
        assert_eq!(
            judge(&limited_429, &settings),
            Judgment::Unavailable(Unavailable {
                reason: Reason::RateLimited,
                extent: Extent::Key,
                named: Some(Named::After {
                    delay: Duration::from_secs(30),
                    received_at: now(),
                }),
            })
        );
    }

    #[test]
    fn redact_url_strips_userinfo_query_and_fragment() {
        assert_eq!(
            super::redact_url(
                "https://user:secret@auth.example.com:8443/oauth/token?api_key=leak#frag"
            ),
            "https://auth.example.com:8443/oauth/token"
        );
        assert_eq!(
            super::redact_url("http://127.0.0.1:9000/v1/chat/completions?token=secret"),
            "http://127.0.0.1:9000/v1/chat/completions"
        );
    }

    #[test]
    fn redact_url_replaces_invalid_url_with_placeholder() {
        assert_eq!(
            super::redact_url("not a url with secret"),
            super::INVALID_URL_PLACEHOLDER
        );
    }

    #[tokio::test]
    async fn shared_no_redirect_client_reuses_client_and_does_not_follow_redirects() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await.unwrap();
                let response = "HTTP/1.1 302 Found\r\nLocation: /redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });

        let url = format!("http://{addr}/start");
        let first = super::shared_no_redirect_client().unwrap();
        let second = super::shared_no_redirect_client().unwrap();

        let resp1 = first.get(&url).send().await.unwrap();
        assert_eq!(resp1.status(), http::StatusCode::FOUND);

        let resp2 = second.get(&url).send().await.unwrap();
        assert_eq!(resp2.status(), http::StatusCode::FOUND);

        server.await.unwrap();
    }

    #[test]
    fn url_parse_error_did_not_reach_wire() {
        let parse_err = url::Url::parse("http://[::1").unwrap_err();
        assert!(!super::error_chain_reached_wire(&parse_err));
    }

    #[test]
    fn http_request_build_error_did_not_reach_wire() {
        let build_err = http::Request::builder()
            .header("bad\r\nname", "value")
            .body(())
            .unwrap_err();
        assert!(!super::error_chain_reached_wire(&build_err));
    }

    #[test]
    fn http_invalid_uri_did_not_reach_wire() {
        let uri_err = "http://[::1".parse::<http::Uri>().unwrap_err();
        assert!(!super::error_chain_reached_wire(&uri_err));
    }

    #[test]
    fn http_invalid_header_value_did_not_reach_wire() {
        let header_err = http::HeaderValue::from_str("bad\r\nvalue").unwrap_err();
        assert!(!super::error_chain_reached_wire(&header_err));
    }

    #[tokio::test]
    async fn reqwest_builder_error_did_not_reach_wire() {
        let client = super::build_client(&super::ClientConfig::default()).unwrap();
        let err = client.get("not a valid url").send().await.unwrap_err();
        assert!(!super::reqwest_error_reached_wire(&err));
        assert!(!super::error_chain_reached_wire(&err));
    }

    #[tokio::test]
    async fn reqwest_connect_refusal_did_not_reach_wire() {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = probe.local_addr().unwrap().port();
        drop(probe);

        let client = super::build_client(&super::ClientConfig::default()).unwrap();
        let err = client
            .get(format!("http://127.0.0.1:{closed_port}/ping"))
            .send()
            .await
            .unwrap_err();
        assert!(!super::reqwest_error_reached_wire(&err));
        assert!(!super::error_chain_reached_wire(&err));
    }

    #[tokio::test]
    async fn reqwest_post_send_eof_reached_wire() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            drop(stream);
        });

        let client = super::build_client(&super::ClientConfig::default()).unwrap();
        let err = client
            .get(format!("http://{addr}/drop"))
            .send()
            .await
            .unwrap_err();
        server.await.unwrap();
        assert!(super::reqwest_error_reached_wire(&err));
        assert!(super::error_chain_reached_wire(&err));
    }

    #[tokio::test]
    async fn reqwest_read_timeout_reached_wire() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            let _ = done_rx.await;
        });

        let client = super::build_client(&super::ClientConfig {
            connect_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_millis(80),
            ..super::ClientConfig::default()
        })
        .unwrap();
        let err = client
            .get(format!("http://{addr}/slow"))
            .send()
            .await
            .unwrap_err();
        let _ = done_tx.send(());
        server.await.unwrap();
        assert!(super::reqwest_error_reached_wire(&err));
        assert!(super::error_chain_reached_wire(&err));
    }

    #[test]
    fn octocrab_invalid_base_uri_did_not_reach_wire() {
        let Err(err) = octocrab::Octocrab::builder().base_uri("://bad uri") else {
            panic!("invalid base_uri should fail");
        };
        assert!(!super::octocrab_error_reached_wire(&err));
    }

    #[tokio::test]
    async fn octocrab_connect_refusal_did_not_reach_wire() {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = probe.local_addr().unwrap().port();
        drop(probe);

        let client = super::build_client(&super::ClientConfig::default()).unwrap();
        let crab = octocrab::Octocrab::builder()
            .base_uri(format!("http://127.0.0.1:{closed_port}"))
            .unwrap()
            .build_with_reqwest(client)
            .unwrap();
        let err = crab._get("/repos/o/r").await.unwrap_err();
        assert!(!super::octocrab_error_reached_wire(&err));
    }

    #[tokio::test]
    async fn octocrab_post_send_eof_reached_wire() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            drop(stream);
        });

        let client = super::build_client(&super::ClientConfig::default()).unwrap();
        let crab = octocrab::Octocrab::builder()
            .base_uri(format!("http://{addr}"))
            .unwrap()
            .build_with_reqwest(client)
            .unwrap();
        let err = crab._get("/repos/o/r").await.unwrap_err();
        server.await.unwrap();
        assert!(super::octocrab_error_reached_wire(&err));
    }
}
