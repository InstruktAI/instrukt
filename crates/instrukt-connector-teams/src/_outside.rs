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
//! - Carries each call's `Gate` wait in a per-call task-local scope so
//!   concurrent requests sharing an `OutsideTransport` never interfere.
//! - Never holds cache locks or writer locks across network I/O.

use std::collections::HashSet;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use http::HeaderName;
use instrukt_connector::{CallMode, ConnectorError};
use instrukt_outside::http::{
    BodyReadError, Judgment, execute_metered, judge_reqwest_error, judge_response, origin_scope,
    read_bounded_body, shared_no_redirect_client,
};
use instrukt_outside::{
    Attempted, CallKey, CallMeter, ChargeRule, Gate, Key, Settings, Tried, Wait,
};
use teams_protocol::{
    Clock, HttpMethod, HttpRequest, HttpResponse, HttpTransport, MAX_CONTINUATION_PAGES,
    ProtocolError, TransportError,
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

tokio::task_local! {
    /// Per-call `Gate` wait recorded by [`OutsideTransport::send`] for the
    /// currently executing connector operation, eliminating cross-request races.
    static CALL_WAIT: Mutex<Option<Wait>>;
}

/// Run an async connector operation with an isolated per-call `Wait` slot so
/// concurrent callers sharing one [`OutsideTransport`] observe only their own
/// `Gate` wait.
pub(crate) async fn with_wait_scope<F, T>(fut: F) -> T
where
    F: Future<Output = T>,
{
    CALL_WAIT.scope(Mutex::new(None), fut).await
}

fn set_call_wait(wait: Option<Wait>) {
    // OutsideTransport can be invoked directly outside an adapter
    // `with_wait_scope` (for example in protocol-level callers); when no
    // task-local wait slot is active on this task, there is no caller slot to
    // populate.
    if CALL_WAIT
        .try_with(|slot| {
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = wait;
        })
        .is_err()
    {}
}

/// Take the `Gate` wait captured for the current task-local connector call.
pub(crate) fn take_call_wait() -> Option<Wait> {
    // Calling outside `with_wait_scope` means no scoped adapter wait slot
    // exists on this task, so returning `None` attaches no wait.
    CALL_WAIT
        .try_with(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner).take())
        .unwrap_or_default()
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
    /// gate, call meter, caller identity, and explicit [`CallMode`].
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
}

impl OutsideTransport {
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
            HttpMethod::Put => reqwest::Method::PUT,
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
            set_call_wait(None);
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
            Attempted::Done(resp) => {
                set_call_wait(None);
                Ok(resp)
            }
            Attempted::Defect(result) => {
                set_call_wait(None);
                result
            }
            Attempted::Wait { wait, error } => {
                set_call_wait(Some(wait));
                match error {
                    Some(result) => result,
                    None => Err(TransportError::GateWait),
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

/// Convert a `ProtocolError` plus this call's `Gate` wait into a `ConnectorError`.
pub(crate) fn connector_error(error: ProtocolError) -> ConnectorError {
    let wait = take_call_wait();
    match wait {
        Some(wait) => ConnectorError::waiting(error.to_string(), wait),
        None => ConnectorError::new(error.to_string()),
    }
}

/// Bounded continuation-page driver shared by Graph and SharePoint pagination
/// loops. Enforces `MAX_CONTINUATION_PAGES` and detects continuation cycles.
#[derive(Debug)]
pub(crate) enum PageLoopError<E> {
    BudgetExceeded,
    Cycle,
    Inner(E),
}

/// A page loop over `what` that did not reach its end, as a `ConnectorError`.
pub(crate) fn page_loop_error(what: &str, error: PageLoopError<ProtocolError>) -> ConnectorError {
    match error {
        PageLoopError::BudgetExceeded => ConnectorError::new(format!(
            "reading {what} exceeded {MAX_CONTINUATION_PAGES} pages"
        )),
        PageLoopError::Cycle => {
            ConnectorError::new(format!("reading {what} met a continuation cycle"))
        }
        PageLoopError::Inner(error) => connector_error(error),
    }
}

/// Stateful bounded continuation-page driver enforcing `MAX_CONTINUATION_PAGES`
/// and cycle detection for both whole-collection and incremental callers.
pub(crate) struct BoundedPager {
    next_link: Option<String>,
    seen_links: HashSet<String>,
    pages: usize,
    done: bool,
}

impl BoundedPager {
    pub(crate) fn new() -> Self {
        Self {
            next_link: None,
            seen_links: HashSet::new(),
            pages: 0,
            done: false,
        }
    }

    pub(crate) async fn next_page<T, E, F, Fut>(
        &mut self,
        fetch_page: F,
    ) -> Result<Option<Vec<T>>, PageLoopError<E>>
    where
        F: FnOnce(Option<String>) -> Fut,
        Fut: Future<Output = Result<(Vec<T>, Option<String>), E>>,
    {
        if self.done {
            return Ok(None);
        }
        if self.pages >= MAX_CONTINUATION_PAGES {
            return Err(PageLoopError::BudgetExceeded);
        }
        self.pages += 1;
        let (items, next) = fetch_page(self.next_link.take())
            .await
            .map_err(PageLoopError::Inner)?;
        match next {
            None => self.done = true,
            Some(link) => {
                if !self.seen_links.insert(link.clone()) {
                    return Err(PageLoopError::Cycle);
                }
                self.next_link = Some(link);
            }
        }
        Ok(Some(items))
    }
}

pub(crate) async fn collect_bounded_pages<T, E, F, Fut>(
    mut fetch_page: F,
) -> Result<Vec<T>, PageLoopError<E>>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: Future<Output = Result<(Vec<T>, Option<String>), E>>,
{
    let mut pager = BoundedPager::new();
    let mut all = Vec::new();
    while let Some(items) = pager.next_page(&mut fetch_page).await? {
        all.extend(items);
    }
    Ok(all)
}
