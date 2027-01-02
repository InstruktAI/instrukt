//! GitHub's REST and GraphQL API as the work record reaches it: one repository,
//! one token, backed by [`octocrab`] and [`instrukt_outside`].

use std::future::Future;
use std::str::FromStr;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde_json::Value;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const MAX_PAGES: usize = 500;

pub use super::_github_error::{GitHubError, OperationAppError};
pub(super) use super::_github_error::{
    Limits, classify_for_gate, graphql_failure, judge_rate_limit, map_octocrab_error,
};

/// A conditional read's answer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Fetched {
    NotModified,
    Fresh { body: Value, etag: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestMethod {
    Post,
    Patch,
    Delete,
}

impl RestMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// A client for one repository backed by [`octocrab::Octocrab`].
pub(crate) struct GitHub {
    client: std::cell::RefCell<Option<(String, octocrab::Octocrab)>>,
    api: String,
    repository: String,
    token: std::cell::RefCell<String>,
    credential: std::cell::RefCell<Option<std::sync::Arc<instrukt_core::github::Credential>>>,
    role: Option<String>,
    operation: instrukt_core::github::Operation,
    clock: super::_apps::Clock,
    apps: Option<std::sync::Arc<super::GitHubAccess>>,
    evict: Option<super::GitHubAccess>,
    gate: instrukt_outside::Gate,
    meter: instrukt_outside::CallMeter,
    caller: String,
    scoped: bool,
}

fn default_gate(clock: super::_apps::Clock) -> instrukt_outside::Gate {
    instrukt_outside::Gate::new(
        std::sync::Arc::new(move || clock.checked_now().unwrap_or(Timestamp::MAX)),
        std::sync::Arc::new(Instant::now),
        instrukt_outside::Report::log(),
    )
}

pub(super) fn meter_raw_response<B>(
    meter: &instrukt_outside::CallMeter,
    key: &instrukt_outside::CallKey,
    result: octocrab::Result<http::Response<B>>,
) -> octocrab::Result<http::Response<B>> {
    match &result {
        Ok(response) => meter.record_http_response(
            key,
            instrukt_outside::ChargeRule::GitHub,
            response.status().as_u16(),
            response.headers(),
            meter.now(),
        ),
        Err(error) if instrukt_runner::github::octocrab_error_reached_wire(error) => {
            meter.record_transport_failure(key, meter.now());
        }
        Err(_) => {}
    }
    result
}

impl GitHub {
    pub fn new(api_url: &str, repository: &str, token: String) -> Self {
        let clock = super::_apps::Clock::starting(Timestamp::now());
        Self {
            client: Default::default(),
            api: api_url.trim_end_matches('/').to_owned(),
            repository: repository.to_owned(),
            token: std::cell::RefCell::new(token),
            credential: Default::default(),
            role: None,
            operation: instrukt_core::github::Operation::Record,
            clock,
            apps: None,
            evict: None,
            gate: default_gate(clock),
            meter: instrukt_outside::CallMeter::new(),
            caller: "work.github".to_owned(),
            scoped: false,
        }
    }

    pub(super) fn with_gate(mut self, gate: instrukt_outside::Gate) -> Self {
        self.gate = gate;
        self
    }

    pub(super) fn with_meter(
        mut self,
        meter: instrukt_outside::CallMeter,
        caller: impl Into<String>,
    ) -> Self {
        self.meter = meter;
        self.caller = caller.into();
        self
    }

    pub(super) fn with_eviction(
        mut self,
        access: super::GitHubAccess,
        role: Option<&str>,
        operation: instrukt_core::github::Operation,
    ) -> Self {
        self.evict = Some(access);
        self.role = role.map(str::to_owned);
        self.operation = operation;
        self
    }

    pub(super) fn meter(&self) -> instrukt_outside::CallMeter {
        self.meter.clone()
    }

    pub(super) fn call_key(&self) -> instrukt_outside::CallKey {
        instrukt_outside::CallKey::new("github", self.api.clone(), self.caller.clone())
    }

    pub(crate) fn for_app(
        access: std::sync::Arc<super::GitHubAccess>,
        api: &str,
        repository: &str,
        role: Option<&str>,
        operation: instrukt_core::github::Operation,
        clock: super::_apps::Clock,
    ) -> Result<Self, GitHubError> {
        let gate = access.gate()?;
        let meter = access.meter();
        let mut gh = Self::new(api, repository, String::new());
        gh.apps = Some(access);
        gh.gate = gate;
        gh.meter = meter;
        gh.caller = operation_caller(operation).to_owned();
        gh.clock = clock;
        gh.role = role.map(str::to_owned);
        gh.operation = operation;
        Ok(gh)
    }

    pub fn for_role(
        &self,
        role: Option<&str>,
        operation: instrukt_core::github::Operation,
    ) -> Self {
        let mut gh = Self::new(&self.api, &self.repository, String::new());
        gh.apps = self.apps.clone();
        gh.gate = self.gate.clone();
        gh.meter = self.meter.clone();
        gh.caller = operation_caller(operation).to_owned();
        gh.scoped = true;
        gh.clock = self.clock;
        gh.role = role.map(str::to_owned);
        gh.operation = operation;
        gh
    }

    pub fn bot(&self) -> Result<instrukt_core::github::Bot, GitHubError> {
        self.credential()?;
        self.credential
            .borrow()
            .as_ref()
            .map(|c| c.bot.clone())
            .ok_or_else(|| GitHubError::Decode {
                path: "App".into(),
                message: "verified bot unavailable".into(),
            })
    }

    fn current_time(&self) -> Result<Timestamp, GitHubError> {
        self.clock.checked_now().ok_or_else(|| GitHubError::Decode {
            path: "App".into(),
            message: "credential clock is out of range".into(),
        })
    }

    fn credential(&self) -> Result<(), GitHubError> {
        let Some(apps) = &self.apps else {
            return Ok(());
        };
        let now = self.current_time()?;
        if self
            .credential
            .borrow()
            .as_ref()
            .is_none_or(|c| c.expires.as_second() <= now.as_second() + 30)
        {
            let credential = apps
                .issue(
                    &self.repository,
                    self.role.as_deref(),
                    self.operation,
                    self.clock,
                )
                .map_err(|error| self.app_failure(error))?;
            *self.token.borrow_mut() = credential.token().to_owned();
            *self.credential.borrow_mut() = Some(credential);
        }
        Ok(())
    }

    /// Classifies an App failure by client scope: setup mismatches and non-403
    /// 4xx refusals on a scoped operation App stay with that todo
    /// ([`GitHubError::OperationApp`]); everything else is a reach failure.
    pub(crate) fn app_failure(&self, error: instrukt_core::github::AppError) -> GitHubError {
        use instrukt_core::github::AppError;
        let local = match &error {
            AppError::Setup(_) => true,
            AppError::Refused { status, .. } => (400..500).contains(status) && *status != 403,
            AppError::Unreachable | AppError::RateLimited { .. } => false,
        };
        if local && self.scoped {
            GitHubError::OperationApp(OperationAppError(error))
        } else {
            GitHubError::App(error)
        }
    }

    pub fn can_write(&self, login: &str) -> Result<bool, GitHubError> {
        Ok(self.collaborator_role(login)?.permission.can_write())
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// `GET /repos/{repository}{path}`, conditional on `etag`.
    pub(crate) fn get(&self, path: &str, etag: Option<&str>) -> Result<Fetched, GitHubError> {
        let crab = self.octocrab()?;
        let route = self.repo_route(path);
        let headers = etag.and_then(if_none_match_header);
        let meter = self.meter();
        let call_key = self.call_key();
        let started = Instant::now();
        let (status, etag, text) = self.call("GET", path, async move {
            let response = meter_raw_response(
                &meter,
                &call_key,
                crab._get_with_headers(route, headers).await,
            )?;
            let status = response.status().as_u16();
            if status == 304 {
                return Ok((status, None, None));
            }
            let etag = extract_etag(&response);
            let response = octocrab::map_github_error(response).await?;
            Ok((status, etag, Some(crab.body_to_string(response).await?)))
        })?;
        log(status, "GET", path, started);
        match text {
            None => Ok(Fetched::NotModified),
            Some(text) => Ok(Fetched::Fresh {
                body: decode(path, &text)?,
                etag,
            }),
        }
    }

    /// `GET` of a resource that must answer fresh.
    pub fn read(&self, path: &str) -> Result<Value, GitHubError> {
        let crab = self.octocrab()?;
        let route = self.repo_route(path);
        let meter = self.meter();
        let call_key = self.call_key();
        let started = Instant::now();
        let (status, answer) = self.call("GET", path, async move {
            let response = meter_raw_response(&meter, &call_key, crab._get(route).await)?;
            let status = response.status().as_u16();
            let response = octocrab::map_github_error(response).await?;
            Ok((status, crab.body_to_string(response).await?))
        })?;
        log(status, "GET", path, started);
        decode(path, &answer)
    }

    /// Every item of a repository list endpoint, validating each `Link`
    /// pagination URL's scheme and authority against the configured API origin
    /// before following it so installation tokens can never be downgraded to
    /// plaintext HTTP or redirected off-origin.
    pub fn list(&self, path: &str) -> Result<Vec<Value>, GitHubError> {
        self.list_from(path, self.repo_route(path))
    }

    /// Every item of an account-scoped list endpoint on the configured API
    /// origin, reusing the same pagination, origin validation, gate, and
    /// metering path as [`Self::list`].
    pub fn list_api(&self, path: &str) -> Result<Vec<Value>, GitHubError> {
        self.list_from(path, path.to_owned())
    }

    fn list_from(&self, path: &str, base_route: String) -> Result<Vec<Value>, GitHubError> {
        let crab = self.octocrab()?;
        let base_uri: http::Uri = self
            .api
            .parse()
            .map_err(|err: http::uri::InvalidUri| GitHubError::Unreachable(err.to_string()))?;
        let sep = if base_route.contains('?') { '&' } else { '?' };
        let route = format!("{base_route}{sep}per_page=100");
        let meter = self.meter();
        let call_key = self.call_key();
        let started = Instant::now();
        let (first_status, mut next_link, first_text) = self.call("GET", path, async move {
            let response = meter_raw_response(&meter, &call_key, crab._get(route).await)?;
            let status = response.status().as_u16();
            let next = super::_github_surfaces::parse_next_link(response.headers());
            let response = octocrab::map_github_error(response).await?;
            let text = crab.body_to_string(response).await?;
            Ok((status, next, text))
        })?;
        let mut items = super::_github_surfaces::decode_array(path, &first_text)?;
        let mut pages = 1usize;
        let mut last_status = first_status;
        while let Some(next) = next_link.take() {
            if !link_admitted(&base_uri, &next) {
                return Err(GitHubError::Decode {
                    path: path.to_owned(),
                    message: "GitHub pagination link changed scheme or origin".into(),
                });
            }
            if pages >= MAX_PAGES {
                return Err(GitHubError::Decode {
                    path: path.to_owned(),
                    message: format!("GitHub pagination exceeded {MAX_PAGES} pages"),
                });
            }
            pages += 1;
            let crab = self.octocrab()?;
            let next_route = next.to_string();
            let meter = self.meter();
            let call_key = self.call_key();
            let (page_status, page_next, page_text) = self.call("GET", path, async move {
                let response = meter_raw_response(&meter, &call_key, crab._get(next_route).await)?;
                let status = response.status().as_u16();
                let next = super::_github_surfaces::parse_next_link(response.headers());
                let response = octocrab::map_github_error(response).await?;
                let text = crab.body_to_string(response).await?;
                Ok((status, next, text))
            })?;
            last_status = page_status;
            items.extend(super::_github_surfaces::decode_array(path, &page_text)?);
            next_link = page_next;
        }
        log(last_status, "GET", path, started);
        Ok(items)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, GitHubError> {
        self.send_to(RestMethod::Post, path, self.repo_route(path), Some(body))
    }

    pub fn patch(&self, path: &str, body: &Value) -> Result<Value, GitHubError> {
        self.send_to(RestMethod::Patch, path, self.repo_route(path), Some(body))
    }

    pub fn delete(&self, path: &str, body: Option<&Value>) -> Result<Value, GitHubError> {
        self.send_to(RestMethod::Delete, path, self.repo_route(path), body)
    }

    /// Account-scoped REST operation on the configured API origin.
    pub fn post_api(&self, path: &str, body: &Value) -> Result<Value, GitHubError> {
        self.send_to(RestMethod::Post, path, path.to_owned(), Some(body))
    }

    fn send_to(
        &self,
        method: RestMethod,
        path: &str,
        route: String,
        body: Option<&Value>,
    ) -> Result<Value, GitHubError> {
        let crab = self.octocrab()?;
        let payload = body.cloned();
        let meter = self.meter();
        let call_key = self.call_key();
        let started = Instant::now();
        let verb = method.as_str();
        let (status, answer) = self.call(verb, path, async move {
            let raw = match method {
                RestMethod::Post => crab._post(route, payload.as_ref()).await,
                RestMethod::Patch => crab._patch(route, payload.as_ref()).await,
                RestMethod::Delete => crab._delete(route, payload.as_ref()).await,
            };
            let response = meter_raw_response(&meter, &call_key, raw)?;
            let status = response.status().as_u16();
            let response = octocrab::map_github_error(response).await?;
            Ok((status, crab.body_to_string(response).await?))
        })?;
        log(status, verb, path, started);
        if answer.trim().is_empty() {
            return Ok(Value::Null);
        }
        decode(path, &answer)
    }

    /// A GraphQL document with its variables; returns `data` or a typed
    /// [`graphql_failure`] when `errors` is non-empty. Classifies GraphQL
    /// rate-limit errors inside the shared [`instrukt_outside::Gate`] attempt
    /// so throttled GraphQL responses arm host-wide gate waits.
    pub fn graphql(&self, document: &str, variables: &Value) -> Result<Value, GitHubError> {
        let (crab, route) = match self.api.strip_suffix("/api/v3") {
            Some(host) => {
                self.credential()?;
                let token = self.token.borrow().clone();
                (build_octocrab(host, &token)?, "/api/graphql")
            }
            None => (self.octocrab()?, "/graphql"),
        };
        let payload = serde_json::json!({ "query": document, "variables": variables });
        let meter = self.meter();
        let call_key = self.call_key();
        let token = self.token.borrow().clone();
        let clock = self.clock;
        let started = Instant::now();
        let (status, data) = self.call_evaluated("POST", "/graphql", async move {
            let map_err = |err: octocrab::Error| {
                let now = clock.checked_now().unwrap_or(Timestamp::MAX);
                map_octocrab_error(err, "POST", "/graphql", now, &token)
            };
            let response =
                meter_raw_response(&meter, &call_key, crab._post(route, Some(&payload)).await)
                    .map_err(map_err)?;
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            let response = octocrab::map_github_error(response)
                .await
                .map_err(map_err)?;
            let answer = crab.body_to_string(response).await.map_err(map_err)?;
            let value = decode("/graphql", &answer)?;
            if let Some(errors) = value["errors"].as_array().filter(|e| !e.is_empty()) {
                let now = clock.checked_now().ok_or_else(|| GitHubError::Decode {
                    path: "App".into(),
                    message: "credential clock is out of range".into(),
                })?;
                return Err(graphql_failure(
                    errors,
                    status,
                    &Limits::read(&headers),
                    now,
                    &token,
                ));
            }
            Ok((status, value["data"].clone()))
        })?;
        log(status, "POST", "/graphql", started);
        Ok(data)
    }

    pub(super) fn call<T, F>(
        &self,
        method: &'static str,
        path: &str,
        future: F,
    ) -> Result<T, GitHubError>
    where
        F: Future<Output = octocrab::Result<T>> + Send,
        T: Send,
    {
        let token = self.token.borrow().clone();
        let clock = self.clock;
        self.call_evaluated(method, path, async move {
            future.await.map_err(|err| {
                let now = clock.checked_now().unwrap_or(Timestamp::MAX);
                map_octocrab_error(err, method, path, now, &token)
            })
        })
    }

    fn call_evaluated<T, F>(
        &self,
        method: &'static str,
        path: &str,
        future: F,
    ) -> Result<T, GitHubError>
    where
        F: Future<Output = Result<T, GitHubError>> + Send,
        T: Send,
    {
        let key = instrukt_outside::Key::new("github", [self.api.as_str()])
            .item(format!("{method} {} {path}", self.repository));
        let gate = self.gate.clone();
        let meter = self.meter.clone();
        let call_key = self.call_key();
        let attempted = instrukt_outside::runtime::block_on(gate.attempt_async(
            &key,
            &instrukt_outside::Settings::default(),
            || async move {
                let outcome = match tokio::time::timeout(REQUEST_TIMEOUT, future).await {
                    Ok(Ok(value)) => return instrukt_outside::Tried::Done(value),
                    Ok(Err(err)) => err,
                    Err(_) => {
                        meter.record_transport_failure(&call_key, meter.now());
                        GitHubError::TransportInterrupted("request timed out".to_owned())
                    }
                };
                classify_for_gate(outcome)
            },
        ))
        .map_err(|err| GitHubError::Unreachable(err.to_string()))?;
        let result = match attempted {
            instrukt_outside::Attempted::Done(value) => Ok(value),
            instrukt_outside::Attempted::Defect(err) => Err(err),
            instrukt_outside::Attempted::Wait {
                error: Some(err), ..
            } => Err(err),
            instrukt_outside::Attempted::Wait { wait, error: None } => {
                if wait.reason() == instrukt_outside::Reason::RateLimited {
                    Err(GitHubError::RateLimited {
                        until: Some(wait.at()),
                    })
                } else {
                    Err(GitHubError::Unreachable(wait.to_string()))
                }
            }
        };
        if let Err(
            GitHubError::Unauthorized { status }
            | GitHubError::Status { status, .. }
            | GitHubError::Refused { status, .. },
        ) = &result
        {
            if matches!(*status, 401 | 403) {
                self.credential.borrow_mut().take();
                self.client.borrow_mut().take();
            }
            if let Some(apps) = &self.apps {
                apps.observe_http_status(
                    &self.repository,
                    self.role.as_deref(),
                    self.operation,
                    *status,
                    false,
                );
            } else if let Some(evict) = &self.evict {
                evict.observe_http_status(
                    &self.repository,
                    self.role.as_deref(),
                    self.operation,
                    *status,
                    false,
                );
            }
        }
        result
    }

    pub(super) fn api(&self) -> &str {
        &self.api
    }

    pub(super) fn repo_route(&self, path: &str) -> String {
        format!("/repos/{}{}", self.repository, path)
    }

    pub(super) fn octocrab(&self) -> Result<octocrab::Octocrab, GitHubError> {
        self.credential()?;
        let token = self.token.borrow().clone();
        if let Some((cached_token, crab)) = self.client.borrow().as_ref()
            && cached_token == &token
        {
            return Ok(crab.clone());
        }
        let crab = build_octocrab(&self.api, &token)?;
        *self.client.borrow_mut() = Some((token, crab.clone()));
        Ok(crab)
    }
}

pub(super) fn operation_caller(operation: instrukt_core::github::Operation) -> &'static str {
    use instrukt_core::github::Operation;
    match operation {
        Operation::Record => "work.reflection",
        Operation::Author => "work.author",
        Operation::Review => "work.review",
        Operation::Board => "work.board",
        Operation::Observe => "runner.ci",
        Operation::ReviewObserve => "runner.review.observe",
        Operation::ReviewPublish => "work.review.publish",
        Operation::ReviewReply => "work.review.reply",
        Operation::ReviewRead => "work.review.read",
        Operation::CompanyRepository => "work.company_repo",
        Operation::ProposalOpen => "runner.proposal",
        Operation::Webhooks => "runner.webhooks",
    }
}

/// Whether a pagination `Link` URI preserves the configured API origin and
/// scheme (or is a path-only relative URI on that origin). Rejects scheme
/// downgrades (`https://` -> `http://`), scheme-relative URIs (`//host/...`),
/// and cross-origin URLs so installation tokens are never sent over plaintext
/// or to another host.
pub(super) fn link_admitted(base: &http::Uri, next: &http::Uri) -> bool {
    match (next.scheme_str(), next.authority()) {
        (None, None) => next.path().starts_with('/') && !next.path().starts_with("//"),
        (Some(scheme), Some(authority)) => {
            base.scheme_str() == Some(scheme)
                && base.authority().map(http::uri::Authority::as_str) == Some(authority.as_str())
        }
        _ => false,
    }
}

pub(super) type BaseOctocrabBuilder = octocrab::OctocrabBuilder<
    octocrab::NoSvc,
    octocrab::DefaultOctocrabBuilderConfig,
    octocrab::NoAuth,
    octocrab::NotLayerReady,
>;

pub(super) enum OctocrabBuildError {
    InvalidBaseUri(String),
    Transport(String),
}

impl OctocrabBuildError {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::InvalidBaseUri(message) | Self::Transport(message) => message,
        }
    }
}

fn octocrab_builder(base_uri: &str) -> octocrab::Result<BaseOctocrabBuilder> {
    // octocrab already sends `X-GitHub-Api-Version: 2022-11-28` via its built-in
    // request headers, so it does not need to be set again here.
    octocrab::Octocrab::builder()
        .base_uri(base_uri)
        .map(|builder| {
            builder
                .add_header(http::header::USER_AGENT, "instrukt".to_owned())
                .add_header(
                    http::header::ACCEPT,
                    "application/vnd.github+json".to_owned(),
                )
        })
}

pub(super) fn build_octocrab_with(
    base_uri: &str,
    configure: impl FnOnce(BaseOctocrabBuilder) -> BaseOctocrabBuilder,
) -> Result<octocrab::Octocrab, OctocrabBuildError> {
    let rt = instrukt_outside::runtime::runtime()
        .map_err(|err| OctocrabBuildError::Transport(err.to_string()))?;
    let _guard = rt.enter();
    let builder = octocrab_builder(base_uri)
        .map_err(|err| OctocrabBuildError::InvalidBaseUri(err.to_string()))?;
    let client = instrukt_outside::http::shared_no_redirect_client()
        .map_err(|err| OctocrabBuildError::Transport(err.to_string()))?;
    configure(builder)
        .build_with_reqwest(client)
        .map_err(|err| OctocrabBuildError::Transport(err.to_string()))
}

fn build_octocrab(base_uri: &str, token: &str) -> Result<octocrab::Octocrab, GitHubError> {
    if !token.is_empty() && http::HeaderValue::from_str(&format!("Bearer {token}")).is_err() {
        return Err(GitHubError::Unauthorized { status: 401 });
    }
    build_octocrab_with(base_uri, |builder| {
        if token.is_empty() {
            builder
        } else {
            builder.personal_token(token.to_owned())
        }
    })
    .map_err(|err| GitHubError::Unreachable(err.into_message()))
}

pub(super) fn if_none_match_header(value: &str) -> Option<http::HeaderMap> {
    let mut map = http::HeaderMap::new();
    if let Ok(tag) = octocrab::etag::EntityTag::from_str(value)
        && octocrab::etag::EntityTag::insert_if_none_match_header(&mut map, tag).is_ok()
    {
        return Some(map);
    }
    map.insert(
        http::header::IF_NONE_MATCH,
        http::HeaderValue::from_str(value).ok()?,
    );
    Some(map)
}

pub(super) fn extract_etag<B>(response: &http::Response<B>) -> Option<String> {
    octocrab::etag::EntityTag::extract_from_response(response)
        .map(|tag| tag.to_string())
        .or_else(|| {
            response
                .headers()
                .get(http::header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        })
}

pub(super) fn decode(path: &str, text: &str) -> Result<Value, GitHubError> {
    serde_json::from_str(text).map_err(|err| GitHubError::Decode {
        path: path.to_owned(),
        message: err.to_string(),
    })
}

pub(super) fn log(status: u16, method: &str, path: &str, started: Instant) {
    tracing::debug!(
        event = "github_request",
        method,
        path,
        status,
        duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "GitHub request"
    );
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    const NOW: i64 = 1_767_225_000;
    const RESET: i64 = 1_767_225_600;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn limits(remaining: Option<&str>, reset: Option<i64>) -> Limits {
        let mut headers = http::HeaderMap::new();
        if let Some(rem) = remaining {
            headers.insert("x-ratelimit-remaining", rem.parse().unwrap());
        }
        if let Some(reset) = reset {
            headers.insert("x-ratelimit-reset", reset.to_string().parse().unwrap());
        }
        Limits::read(&headers)
    }

    fn failure(errors: Value, remaining: Option<&str>) -> GitHubError {
        let errors = errors.as_array().cloned().unwrap_or_default();
        graphql_failure(
            &errors,
            200,
            &limits(remaining, Some(RESET)),
            at(NOW),
            "secret",
        )
    }

    #[test]
    fn an_ok_secondary_limit_naming_no_delay_waits_a_minute_not_the_primary_reset() {
        let secondary = json!([{"message": "You have exceeded a secondary rate limit."}]);
        let error = failure(secondary, Some("4999"));
        assert_eq!(
            error,
            GitHubError::RateLimited {
                until: Some(at(NOW + 60))
            }
        );
        assert!(error.is_reach());
    }

    #[test]
    fn an_entry_typed_rate_limited_defers_until_the_reset() {
        let error = failure(
            json!([{"type": "RATE_LIMITED", "message": "limit"}]),
            Some("4999"),
        );
        assert_eq!(
            error,
            GitHubError::RateLimited {
                until: Some(at(RESET))
            }
        );
    }

    #[test]
    fn no_remaining_requests_defer_even_when_every_entry_is_forbidden() {
        let error = failure(json!([{"type": "FORBIDDEN", "message": "no"}]), Some("0"));
        assert!(matches!(error, GitHubError::RateLimited { until: Some(_) }));
    }

    #[test]
    fn an_answer_whose_every_entry_is_forbidden_is_a_refusal_not_a_reach_failure() {
        let error = failure(
            json!([
                {"type": "FORBIDDEN", "message": "a"},
                {"type": "FORBIDDEN", "message": "b"}
            ]),
            Some("4999"),
        );
        assert!(matches!(error, GitHubError::Refused { status: 200, .. }));
        assert!(!error.is_reach());
    }

    #[test]
    fn an_answer_whose_every_entry_is_not_found_is_an_absence() {
        let error = failure(
            json!([{"type": "NOT_FOUND", "message": "Could not resolve to a node"}]),
            Some("4999"),
        );
        assert!(error.is_absence());
    }

    #[test]
    fn pagination_link_rejects_plaintext_downgrade_and_cross_origin_urls() {
        let base: http::Uri = "https://api.github.com".parse().unwrap();
        assert!(link_admitted(
            &base,
            &"https://api.github.com/repos/o/r/issues?page=2"
                .parse()
                .unwrap()
        ));
        assert!(link_admitted(
            &base,
            &"/repos/o/r/issues?page=2".parse().unwrap()
        ));
        assert!(!link_admitted(
            &base,
            &"http://api.github.com/repos/o/r/issues?page=2"
                .parse()
                .unwrap()
        ));
        assert!(!link_admitted(
            &base,
            &"https://evil.example/repos/o/r/issues?page=2"
                .parse()
                .unwrap()
        ));
        assert!(!link_admitted(
            &base,
            &"//api.github.com/repos/o/r/issues?page=2".parse().unwrap()
        ));
    }

    #[test]
    fn mixed_entry_types_stay_an_ordinary_status() {
        let error = failure(
            json!([{"type": "FORBIDDEN", "message": "a"}, {"type": "NOT_FOUND", "message": "b"}]),
            None,
        );
        assert!(matches!(error, GitHubError::Status { status: 200, .. }));
    }

    #[test]
    fn an_untyped_entry_stays_an_ordinary_status() {
        let error = failure(json!([{"message": "no type"}]), None);
        assert!(matches!(error, GitHubError::Status { status: 200, .. }));
    }

    fn shared() -> GitHub {
        GitHub::new("http://127.0.0.1", "o/r", String::new())
    }

    fn scoped() -> GitHub {
        shared().for_role(Some("builder"), instrukt_core::github::Operation::Author)
    }

    fn refused(status: u16) -> instrukt_core::github::AppError {
        instrukt_core::github::AppError::Refused {
            operation: "/app/installations/2/access_tokens".into(),
            status,
        }
    }

    #[test]
    fn a_setup_mismatch_of_the_shared_credential_stops_the_command() {
        let error = shared().app_failure(instrukt_core::github::AppError::Setup("mismatch".into()));
        assert!(matches!(error, GitHubError::App(_)));
        assert!(error.is_reach());
    }

    #[test]
    fn a_setup_mismatch_of_an_operation_app_stays_with_its_todo() {
        let error = scoped().app_failure(instrukt_core::github::AppError::Setup("mismatch".into()));
        assert!(matches!(error, GitHubError::OperationApp(_)));
        assert!(!error.is_reach());
    }

    #[test]
    fn an_operation_app_refused_with_a_client_error_stays_with_its_todo() {
        let error = scoped().app_failure(refused(404));
        assert!(matches!(error, GitHubError::OperationApp(_)));
        assert!(!error.is_reach());
    }

    #[test]
    fn an_operation_app_refused_as_forbidden_stops_the_command_as_a_possible_throttle() {
        let error = scoped().app_failure(refused(403));
        assert!(matches!(error, GitHubError::App(_)));
        assert!(error.is_reach());
    }

    #[test]
    fn an_operation_app_refused_by_an_unavailable_app_api_stops_the_command() {
        let error = scoped().app_failure(refused(503));
        assert!(matches!(error, GitHubError::App(_)));
        assert!(error.is_reach());
    }

    #[test]
    fn an_operation_app_deferred_by_the_app_api_stops_the_command() {
        let error =
            scoped().app_failure(instrukt_core::github::AppError::RateLimited { until: None });
        assert!(matches!(error, GitHubError::App(_)));
        assert!(error.is_reach());
    }

    #[tokio::test(start_paused = true)]
    async fn map_octocrab_error_classifies_reqwest_timeout_for_gate() {
        // `Duration::ZERO` expires `reqwest`'s `total_timeout` on the first poll
        // before `in_flight` socket I/O runs, so no real-clock race is possible.
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            request_timeout: Duration::ZERO,
            follow_redirects: false,
            ..Default::default()
        })
        .unwrap();
        let crab = octocrab_builder("http://127.0.0.1:1")
            .unwrap()
            .build_with_reqwest(client)
            .unwrap();
        let err = crab._get("/slow").await.unwrap_err();

        let mapped = map_octocrab_error(err, "GET", "/slow", at(NOW), "ghp_secret_tok");
        assert!(matches!(
            classify_for_gate::<()>(mapped),
            instrukt_outside::Tried::Unavailable(
                instrukt_outside::Unavailable {
                    reason: instrukt_outside::Reason::TimedOut,
                    ..
                },
                _,
            )
        ));
    }

    #[tokio::test]
    async fn map_octocrab_error_scrubs_url_and_redacts_token_on_reqwest_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let token = "ghp_secret_tok";
        let client = instrukt_outside::http::shared_no_redirect_client().unwrap();
        let crab = octocrab_builder(&format!("http://{addr}"))
            .unwrap()
            .build_with_reqwest(client.clone())
            .unwrap();
        let reqwest_err = crab
            ._get(format!("/repos/o/r?access_token={token}"))
            .await
            .unwrap_err();
        let mapped_reqwest = map_octocrab_error(reqwest_err, "GET", "/repos/o/r", at(NOW), token);
        insta::assert_snapshot!(
            mapped_reqwest.to_string(),
            @"GitHub is unreachable (error sending request)"
        );

        let status_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let status_addr = status_listener.local_addr().unwrap();
        let body = format!(r#"{{"message":"rejected {token}"}}"#);
        let server = tokio::spawn(async move {
            let (mut stream, _) = status_listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await.unwrap();
            let reply = format!(
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        });
        let status_crab = octocrab_builder(&format!("http://{status_addr}"))
            .unwrap()
            .build_with_reqwest(client)
            .unwrap();
        let response = status_crab._get("/repos/o/r").await.unwrap();
        let status_err = octocrab::map_github_error(response).await.unwrap_err();
        server.await.unwrap();
        let mapped_status = map_octocrab_error(status_err, "GET", "/repos/o/r", at(NOW), token);
        insta::assert_snapshot!(
            mapped_status.to_string(),
            @"GitHub answered GET /repos/o/r with 500: rejected <credential>"
        );
    }

    #[test]
    fn graphql_rate_limit_arms_shared_scope_gate_blocking_subsequent_rest_calls() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            hits_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let body =
                r#"{"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded"}]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nRetry-After: 120\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            std::io::Write::write_all(&mut stream, reply.as_bytes()).unwrap();
        });

        let gh = GitHub::new(&format!("http://{addr}"), "acme/demo", "tok".into());
        let first = gh.graphql("query { viewer { login } }", &serde_json::json!({}));
        assert!(
            matches!(first, Err(GitHubError::RateLimited { until: Some(_) })),
            "GraphQL RATE_LIMITED must return GitHubError::RateLimited: {first:?}"
        );
        server.join().unwrap();

        // A different REST endpoint on the same API origin must immediately be
        // gated at scope extent without sending another HTTP request.
        let second = gh.read("/issues/1");
        assert!(
            matches!(second, Err(GitHubError::RateLimited { until: Some(_) })),
            "shared scope gate must suppress subsequent REST calls: {second:?}"
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
