//! Outside-gate, metered, single-attempt HTTP transport for `teams-protocol`
//! over `instrukt-outside`.
//!
//! - Uses `instrukt_outside::http::shared_no_redirect_client()` (no automatic
//!   redirects, no SDK retry loops).
//! - Counts every wire request (tokens, OpenID/JWKS discovery, Graph pages,
//!   SharePoint queries, Bot Connector sends, redirects, and post-send
//!   failures) under `ChargeRule::AllCharged` and the caller's distinct
//!   identity (`ingress.teams`, `connector.teams`, `company.reply`, etc.).
//! - Long-lived callers pass through `Gate::attempt_async` partitioned by
//!   `(operation, registration, resource)` and preserve `Retry-After` waits.
//! - One-shot CLI callers skip `Gate` retry waits completely while still
//!   metering every wire request.
//! - Never holds cache locks or writer locks across network I/O.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use http::HeaderName;
use instrukt_connector::ConnectorError;
use instrukt_outside::http::{
    BodyReadError, Judgment, execute_metered, judge_reqwest_error, judge_response, origin_scope,
    read_bounded_body, shared_no_redirect_client,
};
use instrukt_outside::{
    Attempted, CallKey, CallMeter, ChargeRule, Gate, Key, Settings, Tried, Wait,
};
use teams_protocol::{
    Clock, HttpMethod, HttpRequest, HttpResponse, HttpTransport, ProtocolError, TransportError,
};
use url::Url;

/// Optional environment variable pointing Microsoft HTTP calls to a local
/// loopback stand-in during tests. Non-loopback values are refused.
pub const API_URL_SETTING: &str = "INSTRUKT_TEAMS_API_URL";

/// Header carrying the original Microsoft target host when routed through a
/// loopback test stand-in (`INSTRUKT_TEAMS_API_URL`).
pub const LOOPBACK_TARGET_HOST_HEADER: &str = "x-instrukt-target-host";

/// Header carrying the original Microsoft target scheme when routed through a
/// loopback test stand-in.
pub const LOOPBACK_TARGET_SCHEME_HEADER: &str = "x-instrukt-target-scheme";

/// Per-request timeout applied to every single-attempt Microsoft HTTP call.
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Caller execution mode controlling whether `Gate` cooldown checks apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallMode {
    /// Long-lived daemon/receiver caller: honors `Gate::attempt_async`
    /// cooldowns partitioned by `(operation, registration, resource)`.
    LongLived,
    /// One-shot CLI caller (`instrukt company reply`, etc.): zero retry waits
    /// and no gate cooldown blocking, while still metering every wire request.
    OneShot,
}

/// Process-scoped endpoint, outside gate, call meter, and caller identity for
/// Microsoft Teams HTTP traffic.
#[derive(Clone)]
pub struct TeamsEndpoint {
    pub(crate) gate: Gate,
    pub(crate) meter: CallMeter,
    pub(crate) caller: String,
    pub(crate) mode: CallMode,
    pub(crate) loopback_base: Option<Url>,
}

impl TeamsEndpoint {
    /// Construct from environment lookup (`INSTRUKT_TEAMS_API_URL`), outside
    /// gate, call meter, and caller identity. Callers beginning with
    /// `"company."` or `"runner.notify"` automatically run in one-shot mode.
    pub fn from_lookup_metered(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
        meter: CallMeter,
        caller: &str,
    ) -> Result<Self, ConnectorError> {
        let mode = if caller.starts_with("company.") || caller == "runner.notify" {
            CallMode::OneShot
        } else {
            CallMode::LongLived
        };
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

    /// Override the caller execution mode explicitly.
    pub fn with_mode(mut self, mode: CallMode) -> Self {
        self.mode = mode;
        self
    }

    /// Build a `teams_protocol::Clock` backed by this endpoint's `Gate` clock.
    pub fn protocol_clock(&self) -> Clock {
        let gate = self.gate.clone();
        Arc::new(move || gate.now())
    }

    /// Create a transport bound to `registration_scope` (digest or `"receiver"`).
    pub fn transport(
        &self,
        registration_scope: impl Into<String>,
    ) -> Result<Arc<OutsideTransport>, ConnectorError> {
        let client = shared_no_redirect_client()
            .map_err(|err| ConnectorError::new(format!("cannot initialize HTTP client: {err}")))?;
        Ok(Arc::new(OutsideTransport {
            client,
            endpoint: self.clone(),
            registration_scope: registration_scope.into(),
            last_wait: Mutex::new(None),
        }))
    }
}

fn is_loopback_url(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// Single-attempt, no-redirect, metered HTTP transport implementing
/// `teams_protocol::HttpTransport`.
pub struct OutsideTransport {
    client: reqwest::Client,
    endpoint: TeamsEndpoint,
    registration_scope: String,
    last_wait: Mutex<Option<Wait>>,
}

impl OutsideTransport {
    /// Take the most recent `Gate` wait recorded on this transport, if any.
    pub fn take_last_wait(&self) -> Option<Wait> {
        self.last_wait
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn record_wait(&self, wait: Wait) {
        *self
            .last_wait
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(wait);
    }

    fn wire_url(&self, original: &Url) -> Result<(Url, Option<(String, String)>), TransportError> {
        let Some(base) = &self.endpoint.loopback_base else {
            return Ok((original.clone(), None));
        };
        let host = original
            .host_str()
            .ok_or(TransportError::Rejected("missing host in request URL"))?;
        let host_header = match original.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        let mut rewritten = base.clone();
        let base_path = base.path().trim_end_matches('/');
        let orig_path = original.path();
        rewritten.set_path(&format!("{base_path}{orig_path}"));
        rewritten.set_query(original.query());
        rewritten.set_fragment(None);
        Ok((rewritten, Some((original.scheme().to_owned(), host_header))))
    }

    fn build_request(&self, req: &HttpRequest) -> Result<reqwest::Request, TransportError> {
        let (wire_url, loopback_meta) = self.wire_url(&req.url)?;
        let method = match req.method {
            HttpMethod::Get => reqwest::Method::GET,
            HttpMethod::Post => reqwest::Method::POST,
        };
        let mut builder = self
            .client
            .request(method, wire_url)
            .timeout(DEFAULT_REQUEST_TIMEOUT);
        for (name, value) in &req.headers {
            builder = builder.header(name, value);
        }
        if let Some((scheme, host)) = loopback_meta {
            builder = builder
                .header(
                    HeaderName::from_static(LOOPBACK_TARGET_SCHEME_HEADER),
                    scheme,
                )
                .header(HeaderName::from_static(LOOPBACK_TARGET_HOST_HEADER), host);
        }
        if let Some(body) = &req.body {
            builder = builder.body(body.clone());
        }
        builder
            .build()
            .map_err(|_| TransportError::Rejected("invalid HTTP request"))
    }

    async fn execute_once(
        &self,
        req: &HttpRequest,
        call_key: &CallKey,
    ) -> Result<HttpResponse, TransportError> {
        let built = self.build_request(req)?;
        let response = execute_metered(
            &self.client,
            built,
            &self.endpoint.meter,
            call_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(map_reqwest_err)?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = read_bounded_body(response, req.max_response_bytes)
            .await
            .map_err(|err| match err {
                BodyReadError::TooLarge { max_bytes } => TransportError::BodyTooLarge { max_bytes },
                BodyReadError::Transport(inner) => map_reqwest_err(inner),
            })?;
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

#[async_trait]
impl HttpTransport for OutsideTransport {
    async fn send(&self, req: HttpRequest) -> Result<HttpResponse, TransportError> {
        let origin = origin_scope(req.url.as_str());
        let call_key = CallKey::new("microsoft", origin.clone(), &self.endpoint.caller);

        if self.endpoint.mode == CallMode::OneShot {
            return self.execute_once(&req, &call_key).await;
        }

        let op = req.kind.as_str();
        let resource = resource_key_for(&req.url);
        let gate_key = Key::new(
            "microsoft",
            [self.registration_scope.as_str(), origin.as_str()],
        )
        .item(format!("{op}:{resource}"));
        let settings = Settings::default();
        let gate = &self.endpoint.gate;

        let attempted = gate
            .attempt_async(&gate_key, &settings, || async {
                let built = match self.build_request(&req) {
                    Ok(built) => built,
                    Err(err) => return Tried::Defect(Err(err)),
                };
                match execute_metered(
                    &self.client,
                    built,
                    &self.endpoint.meter,
                    &call_key,
                    ChargeRule::AllCharged,
                )
                .await
                {
                    Ok(response) => {
                        let status = response.status().as_u16();
                        let headers = response.headers().clone();
                        let received_at = gate.now();
                        let body = match read_bounded_body(response, req.max_response_bytes).await {
                            Ok(body) => body,
                            Err(BodyReadError::TooLarge { max_bytes }) => {
                                return Tried::Defect(Err(TransportError::BodyTooLarge {
                                    max_bytes,
                                }));
                            }
                            Err(BodyReadError::Transport(inner)) => {
                                let judgment = judge_reqwest_error(&inner, &settings);
                                let mapped = map_reqwest_err(inner);
                                return match judgment {
                                    Judgment::Unavailable(unavailable) => {
                                        Tried::Unavailable(unavailable, Err(mapped))
                                    }
                                    Judgment::Success | Judgment::Defect => {
                                        Tried::Defect(Err(mapped))
                                    }
                                };
                            }
                        };
                        let http_resp = HttpResponse {
                            status,
                            headers,
                            body,
                        };
                        match judge_response(
                            http_resp.status,
                            &http_resp.headers,
                            received_at,
                            None,
                            &settings,
                        ) {
                            Judgment::Success => Tried::Done(http_resp),
                            Judgment::Defect => Tried::Defect(Ok(http_resp)),
                            Judgment::Unavailable(unavailable) => {
                                Tried::Unavailable(unavailable, Ok(http_resp))
                            }
                        }
                    }
                    Err(error) => {
                        let judgment = judge_reqwest_error(&error, &settings);
                        let mapped = map_reqwest_err(error);
                        match judgment {
                            Judgment::Unavailable(unavailable) => {
                                Tried::Unavailable(unavailable, Err(mapped))
                            }
                            Judgment::Success | Judgment::Defect => Tried::Defect(Err(mapped)),
                        }
                    }
                }
            })
            .await;

        match attempted {
            Attempted::Done(resp) => Ok(resp),
            Attempted::Defect(result) => result,
            Attempted::Wait { wait, error } => {
                self.record_wait(wait);
                match error {
                    Some(result) => result,
                    None => Err(TransportError::Rejected("outside gate cooldown active")),
                }
            }
        }
    }
}

fn map_reqwest_err(err: reqwest::Error) -> TransportError {
    if err.is_timeout() {
        TransportError::Timeout
    } else if err.is_connect() {
        TransportError::Connect
    } else if err.is_builder() {
        TransportError::Rejected("invalid HTTP request")
    } else {
        TransportError::Uncertain
    }
}

/// Credential-free bounded resource path key used to partition cooldowns by
/// `(operation, registration, resource)` without exposing query strings.
fn resource_key_for(url: &Url) -> String {
    let path = url.path().trim_matches('/');
    let mut out = String::new();
    for (idx, seg) in path.split('/').take(4).enumerate() {
        if idx > 0 {
            out.push('/');
        }
        out.push_str(&seg[..seg.len().min(48)]);
    }
    if out.is_empty() { "/".to_owned() } else { out }
}

/// Convert a `ProtocolError` plus any `Gate` wait into a `ConnectorError`.
pub(crate) fn connector_error(
    error: ProtocolError,
    transport: &OutsideTransport,
) -> ConnectorError {
    let wait = transport.take_last_wait();
    match wait {
        Some(wait) => ConnectorError::waiting(error.to_string(), wait),
        None => ConnectorError::new(error.to_string()),
    }
}
