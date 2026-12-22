//! Outside-gate, metered, single-attempt, no-redirect HTTP transport for Meta
//! WhatsApp Cloud API over `instrukt-outside`.
//!
//! - Uses `instrukt_outside::http::shared_no_redirect_client()` so redirects
//!   can never leak the Meta bearer token to an untrusted host.
//! - Enforces an explicit HTTPS Meta CDN host allowlist on media downloads
//!   BEFORE any loopback test rewrite so SSRF defenses remain active in tests.
//! - Counts every wire request under `ChargeRule::AllCharged` and the caller's
//!   identity (`connector.whatsapp`, `helpdesk.reply`, etc.).
//! - Long-lived callers pass through `Gate::attempt_async` partitioned strictly
//!   per `(company, connector, operation)` so multiple named WhatsApp
//!   connectors in one company home never collide on rate-limit waits.
//! - Never includes bearer tokens or ephemeral media download URLs in error
//!   messages or logs.

use std::time::Duration;

use http::HeaderValue;
use instrukt_connector::{CallMode, ConnectorError};
use instrukt_outside::http::{
    BodyReadError, Judgment, execute_metered, judge_reqwest_error, judge_response, origin_scope,
    read_bounded_body, shared_no_redirect_client,
};
use instrukt_outside::{Attempted, CallKey, CallMeter, ChargeRule, Gate, Key, Settings, Tried};
use serde::Deserialize;
use url::{Host, Url};

/// Optional environment variable pointing Meta Graph/media HTTP calls to a
/// local loopback stand-in during tests. Non-loopback values are refused.
pub const API_URL_SETTING: &str = "INSTRUKT_WHATSAPP_API_URL";

/// Header carrying the original Meta target host when routed through a
/// loopback test stand-in (`INSTRUKT_WHATSAPP_API_URL`).
pub const LOOPBACK_TARGET_HOST_HEADER: &str = "x-instrukt-target-host";

/// Header carrying the original Meta target scheme when routed through a
/// loopback test stand-in (`INSTRUKT_WHATSAPP_API_URL`).
pub const LOOPBACK_TARGET_SCHEME_HEADER: &str = "x-instrukt-target-scheme";

/// Production Meta Graph API origin.
pub const GRAPH_API_ORIGIN: &str = "https://graph.facebook.com";

/// Approved HTTPS host suffixes for Meta WhatsApp Cloud API media downloads.
pub const APPROVED_MEDIA_HOST_SUFFIXES: &[&str] = &[
    "lookaside.fbsbx.com",
    "fbsbx.com",
    "whatsapp.net",
    "fbcdn.net",
];

/// Meta Graph API error code indicating more than 24 hours have elapsed since
/// the customer's last inbound message (customer-service window closed).
pub const META_ERROR_REENGAGEMENT_WINDOW_CLOSED: i64 = 131_047;

/// Meta Graph API error codes indicating throttling / rate limits.
const META_RATE_LIMIT_ERROR_CODES: &[i64] = &[4, 17, 32, 613, 80_007, 130_429, 131_048, 131_056];

/// Per-request timeout applied to Graph API metadata and posting calls.
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Per-request timeout applied to streaming media downloads.
const MEDIA_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// Maximum response body size read for Graph API JSON responses (512 KiB).
const MAX_JSON_RESPONSE_BYTES: usize = 512 * 1024;

/// Process-scoped endpoint, outside gate, call meter, and caller identity for
/// Meta WhatsApp Cloud API traffic.
#[derive(Clone)]
pub struct WhatsAppEndpoint {
    pub(crate) gate: Gate,
    pub(crate) meter: CallMeter,
    pub(crate) caller: String,
    pub(crate) mode: CallMode,
    pub(crate) loopback_base: Option<Url>,
}

impl WhatsAppEndpoint {
    /// Construct from environment lookup (`INSTRUKT_WHATSAPP_API_URL`),
    /// outside gate, call meter, caller identity, and explicit [`CallMode`].
    pub fn from_lookup_metered(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
        meter: CallMeter,
        caller: &str,
        mode: CallMode,
    ) -> Result<Self, ConnectorError> {
        let loopback_base = match lookup(API_URL_SETTING)
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            None => None,
            Some(raw) => {
                let parsed = Url::parse(raw).map_err(|_| {
                    ConnectorError::new(format!("{API_URL_SETTING} must be a valid loopback URL"))
                })?;
                if !matches!(parsed.scheme(), "http" | "https") || !is_loopback_url(&parsed) {
                    return Err(ConnectorError::new(format!(
                        "{API_URL_SETTING} must point to a loopback address (127.0.0.1, ::1, or localhost)"
                    )));
                }
                if !parsed.username().is_empty() || parsed.password().is_some() {
                    return Err(ConnectorError::new(format!(
                        "{API_URL_SETTING} must not carry credentials"
                    )));
                }
                Some(parsed)
            }
        };
        Ok(Self {
            gate,
            meter,
            caller: caller.to_owned(),
            mode,
            loopback_base,
        })
    }

    pub(crate) fn transport(
        &self,
        company: &str,
        connector: &str,
    ) -> Result<WhatsAppTransport, ConnectorError> {
        let client = shared_no_redirect_client()
            .map_err(|err| ConnectorError::new(format!("cannot initialize HTTP client: {err}")))?;
        Ok(WhatsAppTransport {
            client,
            endpoint: self.clone(),
            company: company.to_owned(),
            connector: connector.to_owned(),
        })
    }
}

fn is_loopback_url(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Validates that `raw` is an approved Meta HTTPS media CDN URL with no
/// embedded credentials, no IP literal, and an approved host suffix.
pub fn validate_approved_media_url(raw: &str) -> Result<Url, ConnectorError> {
    let parsed = Url::parse(raw)
        .map_err(|_| ConnectorError::new("Meta returned an invalid media download URL"))?;
    if parsed.scheme() != "https" {
        return Err(ConnectorError::new(
            "refusing non-HTTPS media download URL from Meta",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ConnectorError::new(
            "refusing media download URL carrying embedded credentials",
        ));
    }
    let Some(Host::Domain(domain)) = parsed.host() else {
        return Err(ConnectorError::new(
            "refusing media download URL targeting an IP literal or missing host",
        ));
    };
    let lower = domain.to_ascii_lowercase();
    let allowed = APPROVED_MEDIA_HOST_SUFFIXES.iter().any(|suffix| {
        lower == *suffix
            || lower
                .strip_suffix(suffix)
                .is_some_and(|prefix| prefix.ends_with('.'))
    });
    if !allowed {
        return Err(ConnectorError::new(
            "refusing media download URL outside approved Meta CDN hosts",
        ));
    }
    Ok(parsed)
}

/// Parsed Meta Graph API error object (sanitized — never carries tokens or URLs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GraphApiError {
    pub status: u16,
    pub code: Option<i64>,
    pub subcode: Option<i64>,
    pub message: String,
}

impl GraphApiError {
    pub(crate) fn is_window_expired(&self) -> bool {
        self.code == Some(META_ERROR_REENGAGEMENT_WINDOW_CLOSED)
    }

    pub(crate) fn is_rate_limited(&self) -> bool {
        self.status == 429
            || self
                .code
                .is_some_and(|code| META_RATE_LIMIT_ERROR_CODES.contains(&code))
    }

    pub(crate) fn is_auth_failure(&self) -> bool {
        self.status == 401 || self.code == Some(190)
    }
}

#[derive(Deserialize)]
struct MetaErrorEnvelope {
    error: Option<MetaErrorBody>,
}

#[derive(Deserialize)]
struct MetaErrorBody {
    code: Option<i64>,
    error_subcode: Option<i64>,
    message: Option<String>,
}

pub(crate) fn parse_graph_error(status: u16, body: &[u8]) -> GraphApiError {
    if let Ok(env) = serde_json::from_slice::<MetaErrorEnvelope>(body)
        && let Some(err) = env.error
    {
        let message = err
            .message
            .map(|m| sanitize_diagnostic(&m))
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| format!("Meta Graph API returned HTTP {status}"));
        return GraphApiError {
            status,
            code: err.code,
            subcode: err.error_subcode,
            message,
        };
    }
    GraphApiError {
        status,
        code: None,
        subcode: None,
        message: format!("Meta Graph API returned HTTP {status}"),
    }
}

fn sanitize_diagnostic(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(240)
        .collect()
}

/// Response returned by a Graph API JSON call.
pub(crate) struct JsonResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Response returned by a bounded streaming media download.
pub(crate) enum MediaDownloadResponse {
    Ok {
        bytes: Vec<u8>,
        content_type: Option<String>,
    },
    TooLarge,
    NotPermitted,
    HttpError(GraphApiError),
}

/// Per-connector scoped, single-attempt, metered HTTP client for Meta Cloud API.
#[derive(Clone)]
pub(crate) struct WhatsAppTransport {
    client: reqwest::Client,
    endpoint: WhatsAppEndpoint,
    company: String,
    connector: String,
}

impl WhatsAppTransport {
    /// Rewrite `target` onto `loopback_base` when running against a loopback
    /// test stand-in, recording original host/scheme in request headers.
    fn wire_url(&self, target: &Url) -> (Url, Option<(String, String)>) {
        let Some(base) = &self.endpoint.loopback_base else {
            return (target.clone(), None);
        };
        let mut rewritten = base.clone();
        let base_path = base.path().trim_end_matches('/');
        rewritten.set_path(&format!("{base_path}{}", target.path()));
        rewritten.set_query(target.query());
        rewritten.set_fragment(None);
        let orig_host = target.host_str().unwrap_or_default().to_owned();
        let orig_scheme = target.scheme().to_owned();
        (rewritten, Some((orig_host, orig_scheme)))
    }

    fn call_key(&self, target: &Url) -> CallKey {
        CallKey::new("meta", origin_scope(target.as_str()), &self.endpoint.caller)
    }

    fn gate_key(&self, operation: &str) -> Key {
        Key::new("meta", [self.company.as_str(), self.connector.as_str()]).item(operation)
    }

    fn build_request(
        &self,
        method: reqwest::Method,
        target: &Url,
        access_token: &str,
        json_body: Option<&[u8]>,
        timeout: Duration,
        accept_json: bool,
    ) -> Result<reqwest::Request, ConnectorError> {
        let (wire_url, orig) = self.wire_url(target);
        let auth = HeaderValue::from_str(&format!("Bearer {access_token}"))
            .map_err(|_| ConnectorError::new("invalid Meta access token header value"))?;
        let mut builder = self
            .client
            .request(method, wire_url)
            .timeout(timeout)
            .header(http::header::AUTHORIZATION, auth);
        if accept_json {
            builder = builder.header(http::header::ACCEPT, "application/json");
        }
        if let Some(bytes) = json_body {
            builder = builder
                .header(http::header::CONTENT_TYPE, "application/json")
                .body(bytes.to_vec());
        }
        if let Some((host, scheme)) = orig {
            builder = builder
                .header(LOOPBACK_TARGET_HOST_HEADER, host)
                .header(LOOPBACK_TARGET_SCHEME_HEADER, scheme);
        }
        builder
            .build()
            .map_err(|_| ConnectorError::new("invalid Meta HTTP request"))
    }

    /// Execute one single-attempt Graph API GET or POST JSON request through
    /// the outside gate and call meter.
    pub(crate) async fn request_json(
        &self,
        operation: &str,
        method: reqwest::Method,
        target: &Url,
        access_token: &str,
        json_body: Option<&serde_json::Value>,
    ) -> Result<JsonResponse, ConnectorError> {
        let body_bytes = match json_body {
            Some(v) => Some(
                serde_json::to_vec(v)
                    .map_err(|err| ConnectorError::new(format!("JSON encode failed: {err}")))?,
            ),
            None => None,
        };
        let call_key = self.call_key(target);
        let settings = Settings::default();

        let try_once = || async {
            let built = match self.build_request(
                method.clone(),
                target,
                access_token,
                body_bytes.as_deref(),
                DEFAULT_REQUEST_TIMEOUT,
                true,
            ) {
                Ok(req) => req,
                Err(err) => return Tried::Defect(err),
            };
            let response = match execute_metered(
                &self.client,
                built,
                &self.endpoint.meter,
                &call_key,
                ChargeRule::AllCharged,
            )
            .await
            {
                Ok(resp) => resp,
                Err(err) => {
                    let cause =
                        ConnectorError::new(format!("Meta API transport error ({operation})"));
                    return match judge_reqwest_error(&err, &settings) {
                        Judgment::Unavailable(u) => Tried::Unavailable(u, cause),
                        Judgment::Success | Judgment::Defect => Tried::Defect(cause),
                    };
                }
            };
            let status = response.status();
            let headers = response.headers().clone();
            let received_at = self.endpoint.gate.now();
            let bytes = match read_bounded_body(response, MAX_JSON_RESPONSE_BYTES).await {
                Ok(b) => b,
                Err(BodyReadError::TooLarge { .. }) => {
                    return Tried::Defect(ConnectorError::new(
                        "Meta Graph API response exceeded size bound",
                    ));
                }
                Err(BodyReadError::Transport(inner)) => {
                    let cause = ConnectorError::new(format!(
                        "Meta API response read interrupted ({operation})"
                    ));
                    return match judge_reqwest_error(&inner, &settings) {
                        Judgment::Unavailable(u) => Tried::Unavailable(u, cause),
                        Judgment::Success | Judgment::Defect => Tried::Defect(cause),
                    };
                }
            };
            let api_err =
                (!status.is_success()).then(|| parse_graph_error(status.as_u16(), &bytes));
            if let Some(err) = &api_err
                && err.is_rate_limited()
            {
                let cause = ConnectorError::new(format!(
                    "Meta API rate limited ({operation}): {}",
                    err.message
                ));
                return match judge_response(429, &headers, received_at, None, &settings) {
                    Judgment::Unavailable(u) => Tried::Unavailable(u, cause),
                    Judgment::Success | Judgment::Defect => Tried::Defect(cause),
                };
            }
            if status.is_server_error() {
                let cause = ConnectorError::new(format!(
                    "Meta API server error HTTP {} ({operation})",
                    status.as_u16()
                ));
                return match judge_response(status.as_u16(), &headers, received_at, None, &settings)
                {
                    Judgment::Unavailable(u) => Tried::Unavailable(u, cause),
                    Judgment::Success | Judgment::Defect => Tried::Defect(cause),
                };
            }
            Tried::Done(JsonResponse {
                status: status.as_u16(),
                body: bytes,
            })
        };

        match self.endpoint.mode {
            CallMode::OneShot => match try_once().await {
                Tried::Done(resp) => Ok(resp),
                Tried::Defect(err) | Tried::Unavailable(_, err) => Err(err),
            },
            CallMode::LongLived => {
                let key = self.gate_key(operation);
                match self
                    .endpoint
                    .gate
                    .attempt_async(&key, &settings, try_once)
                    .await
                {
                    Attempted::Done(resp) => Ok(resp),
                    Attempted::Defect(err) => Err(err),
                    Attempted::Wait { wait, error } => {
                        let cause = error
                            .map(|e| e.cause)
                            .unwrap_or_else(|| format!("Meta API cooling down ({operation})"));
                        Err(ConnectorError::waiting(cause, wait))
                    }
                }
            }
        }
    }

    /// Execute one bounded, no-redirect HTTPS media download from an already
    /// allowlist-validated Meta CDN URL.
    pub(crate) async fn download_media(
        &self,
        approved_url: &Url,
        access_token: &str,
        max_bytes: usize,
    ) -> Result<MediaDownloadResponse, ConnectorError> {
        let call_key = self.call_key(approved_url);
        let settings = Settings::default();

        let try_once = || async {
            let built = match self.build_request(
                reqwest::Method::GET,
                approved_url,
                access_token,
                None,
                MEDIA_DOWNLOAD_TIMEOUT,
                false,
            ) {
                Ok(req) => req,
                Err(err) => return Tried::Defect(err),
            };
            let response = match execute_metered(
                &self.client,
                built,
                &self.endpoint.meter,
                &call_key,
                ChargeRule::AllCharged,
            )
            .await
            {
                Ok(resp) => resp,
                Err(err) => {
                    let cause = ConnectorError::new("Meta media download transport error");
                    return match judge_reqwest_error(&err, &settings) {
                        Judgment::Unavailable(u) => Tried::Unavailable(u, cause),
                        Judgment::Success | Judgment::Defect => Tried::Defect(cause),
                    };
                }
            };
            let status = response.status();
            let headers = response.headers().clone();
            let received_at = self.endpoint.gate.now();
            // Redirects are disabled: a 3xx from Meta CDN must fail closed so
            // the Meta bearer token is never forwarded to another host.
            if status.is_redirection() {
                return Tried::Done(MediaDownloadResponse::NotPermitted);
            }
            if status == http::StatusCode::UNAUTHORIZED || status == http::StatusCode::FORBIDDEN {
                return Tried::Done(MediaDownloadResponse::NotPermitted);
            }
            if !status.is_success() {
                if status == http::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                    let cause = ConnectorError::new(format!(
                        "Meta media download HTTP {}",
                        status.as_u16()
                    ));
                    return match judge_response(
                        status.as_u16(),
                        &headers,
                        received_at,
                        None,
                        &settings,
                    ) {
                        Judgment::Unavailable(u) => Tried::Unavailable(u, cause),
                        Judgment::Success | Judgment::Defect => Tried::Defect(cause),
                    };
                }
                let body = read_bounded_body(response, 8 * 1024)
                    .await
                    .unwrap_or_default();
                return Tried::Done(MediaDownloadResponse::HttpError(parse_graph_error(
                    status.as_u16(),
                    &body,
                )));
            }
            if response
                .content_length()
                .is_some_and(|len| len > max_bytes as u64)
            {
                return Tried::Done(MediaDownloadResponse::TooLarge);
            }
            let content_type = headers
                .get(http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|ct| ct.split(';').next().unwrap_or(ct).trim().to_owned())
                .filter(|ct| !ct.is_empty());

            match read_bounded_body(response, max_bytes).await {
                Ok(bytes) => Tried::Done(MediaDownloadResponse::Ok {
                    bytes,
                    content_type,
                }),
                Err(BodyReadError::TooLarge { .. }) => Tried::Done(MediaDownloadResponse::TooLarge),
                Err(BodyReadError::Transport(inner)) => {
                    let cause = ConnectorError::new("Meta media download stream interrupted");
                    match judge_reqwest_error(&inner, &settings) {
                        Judgment::Unavailable(u) => Tried::Unavailable(u, cause),
                        Judgment::Success | Judgment::Defect => Tried::Defect(cause),
                    }
                }
            }
        };

        match self.endpoint.mode {
            CallMode::OneShot => match try_once().await {
                Tried::Done(resp) => Ok(resp),
                Tried::Defect(err) | Tried::Unavailable(_, err) => Err(err),
            },
            CallMode::LongLived => {
                let key = self.gate_key("media.download");
                match self
                    .endpoint
                    .gate
                    .attempt_async(&key, &settings, try_once)
                    .await
                {
                    Attempted::Done(resp) => Ok(resp),
                    Attempted::Defect(err) => Err(err),
                    Attempted::Wait { wait, error } => {
                        let cause = error
                            .map(|e| e.cause)
                            .unwrap_or_else(|| "Meta media download cooling down".to_owned());
                        Err(ConnectorError::waiting(cause, wait))
                    }
                }
            }
        }
    }
}
