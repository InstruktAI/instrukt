//! Signed, project- and company-scoped loopback intake. Acceptance ends at
//! cluster append.
mod _admission;
mod _conversations;
mod _feedback;
mod _github;
mod _helpdesk;
mod _protocol;

use std::collections::BTreeMap;
use std::io::Read as _;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{
    Configuration, SecretSource, WebhookHome, WebhookProtocol, bearer_secret_conflicts,
    company_homes, https_ingress_url_admitted, webhook_domain,
};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::machine_id;
use instrukt_core::publication::PublishedRecord;
use jiff::Timestamp;
use sha2::{Digest, Sha256};
use tiny_http::{Method, Request, Response, Server};

use crate::events::{
    EventEnvelope, EventHome, EventHomeOwner, EventRef, ReferenceKind, occurrence_id,
};

pub use _github::{GithubView, github_view};
pub use _helpdesk::{
    HELPDESK_VERIFY_PREFIX, handle_helpdesk_verify_http, handle_helpdesk_verify_request,
    publish_verification_trigger_best_effort,
};

#[derive(Debug, thiserror::Error)]
pub enum WebhookError {
    #[error(transparent)]
    Config(#[from] instrukt_core::config::ConfigError),
    #[error(transparent)]
    Machine(#[from] instrukt_core::machine::MachineError),
    #[error("this computer is not the configured ingress")]
    Placement,
    #[error("no enabled registered project or company home declares a readable webhook source")]
    NoSources,
    #[error(transparent)]
    Registration(#[from] instrukt_core::publication::PublicationStateError),
    #[error("{home}: {detail}")]
    Declaration { home: String, detail: String },
    #[error("webhook listener failed: {0}")]
    Listen(std::io::Error),
}

pub struct PreparedReceiver {
    listener: TcpListener,
    installed_port: Option<u16>,
}
pub struct ServeRequest<'a> {
    pub home: &'a Home,
    pub clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    pub socket_activation: bool,
    pub prepared: Option<PreparedReceiver>,
    pub conversation_intake: Arc<dyn crate::interfaces::ConversationIntake>,
    pub meter: instrukt_outside::CallMeter,
    pub shutdown: Option<tokio::sync::watch::Receiver<bool>>,
}
pub fn serve_prepared(request: ServeRequest<'_>) -> Result<(), WebhookError> {
    let ServeRequest {
        home,
        clock,
        socket_activation,
        prepared,
        conversation_intake,
        meter,
        shutdown,
    } = request;
    let inspection = home.clone();
    let computer = machine_id(home)?;
    let global = Configuration::load_global(&inspection)?;
    let ingress = global.ingress()?;
    if ingress.computer != computer {
        return Err(WebhookError::Placement);
    }
    let has_conversation_routes = global
        .conversation_routes()
        .is_ok_and(|routes| !routes.is_empty());
    let has_feedback_receiver = matches!(
        instrukt_core::config::inspect_global_feedback_receiver(&inspection),
        Ok(instrukt_core::config::FeedbackAdmission::Admitted(_))
    );
    if !has_conversation_routes && !has_feedback_receiver && !global.events_active(&inspection)? {
        return Err(WebhookError::NoSources);
    }
    let has_https_ingress_url = ingress
        .url
        .as_deref()
        .is_some_and(https_ingress_url_admitted);
    let mut demand = false;
    let mut invalid = None;
    for record in PublishedRecord::load_all(home)? {
        let declaration = (|| -> Result<bool, String> {
            let config = Configuration::load(&inspection, Some(&record.checkout))
                .map_err(|_| "cannot read webhook configuration".to_owned())?;
            let sources = config.webhooks().map_err(|error| error.to_string())?;
            let webhook_home = WebhookHome::Project(record.project.clone());
            let mut valid_source = false;
            let mut first_error = None;
            for (domain, source) in &sources {
                let check = (|| -> Result<(), String> {
                    let protocol = source.protocol().map_err(|error| error.to_string())?;
                    if protocol == WebhookProtocol::Bearer && !has_https_ingress_url {
                        return Err("bearer webhooks require an https ingress.url".to_owned());
                    }
                    let resolved = source
                        .resolve(home, &SecretSource::Machine)
                        .map_err(|error| error.to_string())?;
                    if protocol == WebhookProtocol::Bearer
                        && bearer_secret_conflicts(
                            home,
                            Some(&webhook_home),
                            domain,
                            &resolved,
                            Some((&sources, &SecretSource::Machine)),
                        )
                    {
                        return Err(
                            "bearer token is shared with another webhook source; configure a dedicated secret"
                                .to_owned(),
                        );
                    }
                    Ok(())
                })();
                match check {
                    Ok(()) => valid_source = true,
                    Err(detail) => {
                        tracing::warn!(event = "webhook_declaration_unreadable", project = %record.project, domain = %domain, error = %detail);
                        if first_error.is_none() {
                            first_error = Some(detail);
                        }
                    }
                }
            }
            if valid_source {
                Ok(true)
            } else if let Some(detail) = first_error {
                Err(detail)
            } else {
                Ok(false)
            }
        })();
        match declaration {
            Ok(enabled) => demand |= enabled,
            Err(detail) => {
                tracing::warn!(event = "webhook_declaration_unreadable", project = %record.project, error = %detail);
                invalid = Some(WebhookError::Declaration {
                    home: format!("project {}", record.project),
                    detail,
                });
            }
        }
    }
    if ingress.url.is_some() || has_conversation_routes || has_feedback_receiver {
        demand = true;
    }
    for (name, config) in company_homes(&inspection)? {
        let declaration = (|| -> Result<bool, String> {
            let config = config.map_err(|error| error.to_string())?;
            let sources = config.webhooks().map_err(|error| error.to_string())?;
            let secret_source = SecretSource::Company(name.clone());
            let webhook_home = WebhookHome::Company(name.clone());
            let mut valid_source = false;
            let mut first_error = None;
            for (domain, source) in &sources {
                let check = (|| -> Result<(), String> {
                    let protocol = source.protocol().map_err(|error| error.to_string())?;
                    if protocol == WebhookProtocol::Bearer && !has_https_ingress_url {
                        return Err("bearer webhooks require an https ingress.url".to_owned());
                    }
                    let resolved = source
                        .resolve(home, &secret_source)
                        .map_err(|error| error.to_string())?;
                    if protocol == WebhookProtocol::Bearer
                        && bearer_secret_conflicts(
                            home,
                            Some(&webhook_home),
                            domain,
                            &resolved,
                            Some((&sources, &secret_source)),
                        )
                    {
                        return Err(
                            "bearer token is shared with another webhook source; configure a dedicated secret"
                                .to_owned(),
                        );
                    }
                    Ok(())
                })();
                match check {
                    Ok(()) => valid_source = true,
                    Err(detail) => {
                        tracing::warn!(event = "webhook_declaration_unreadable", company = %name, domain = %domain, error = %detail);
                        if first_error.is_none() {
                            first_error = Some(detail);
                        }
                    }
                }
            }
            let has_public_visitors = config.connectors().is_ok_and(|conns| {
                conns
                    .iter()
                    .any(|c| c.admit == instrukt_core::config::ConnectorAdmit::PublicVisitors)
            });
            if valid_source || has_public_visitors {
                Ok(true)
            } else if let Some(detail) = first_error {
                Err(detail)
            } else {
                Ok(false)
            }
        })();
        match declaration {
            Ok(enabled) => demand |= enabled,
            Err(detail) => {
                tracing::warn!(event = "webhook_declaration_unreadable", company = %name, error = %detail);
                invalid = Some(WebhookError::Declaration {
                    home: format!("company {name}"),
                    detail,
                });
            }
        }
    }
    if !demand {
        return Err(invalid.unwrap_or(WebhookError::NoSources));
    }
    let prepared = if socket_activation {
        Some(match prepared {
            Some(prepared) => prepared,
            None => prepare_activation(home)?,
        })
    } else {
        None
    };
    let installed_port = prepared.as_ref().and_then(|p| p.installed_port);
    let listener = match prepared {
        Some(prepared) => prepared.listener,
        None => TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, ingress.port))
            .map_err(WebhookError::Listen)?,
    };
    let address = listener.local_addr().map_err(WebhookError::Listen)?;
    if address.ip() != std::net::Ipv4Addr::LOCALHOST
        || address.port() != installed_port.unwrap_or(ingress.port)
    {
        return Err(WebhookError::Listen(std::io::Error::other(
            "service-manager socket does not match configured loopback ingress port",
        )));
    }
    listener
        .set_nonblocking(false)
        .map_err(WebhookError::Listen)?;
    let server = Server::from_listener(listener, None)
        .map_err(|_| WebhookError::Listen(std::io::Error::other("cannot create HTTP server")))?;
    let conversation_supervisor = _conversations::ConversationIngressSupervisor::new(
        home.clone(),
        computer.as_str().to_owned(),
        Arc::clone(&clock),
        conversation_intake,
        meter,
    );
    let feedback_supervisor = _feedback::FeedbackIngressSupervisor::new(home.clone());
    struct DrainGuard<'a>(
        &'a _conversations::ConversationIngressSupervisor,
        &'a _feedback::FeedbackIngressSupervisor,
    );
    impl Drop for DrainGuard<'_> {
        fn drop(&mut self) {
            self.0.shutdown_and_drain();
            self.1.shutdown_and_drain();
        }
    }
    let _drain_guard = DrainGuard(&conversation_supervisor, &feedback_supervisor);

    tracing::info!(
        event = "webhooks_listening",
        port = ingress.port,
        "signed webhook receiver ready on loopback"
    );
    loop {
        if shutdown.as_ref().is_some_and(|stop| *stop.borrow()) {
            return Ok(());
        }
        // A valid placement change withdraws this receiver even when no requests arrive.
        match Configuration::load_global(&inspection).and_then(|config| config.ingress()) {
            Ok(current) if current.computer != computer => return Err(WebhookError::Placement),
            Ok(_) => {}
            Err(error) => tracing::warn!(event = "webhook_configuration_invalid", error = %error),
        }
        let Some(mut request) = server
            .recv_timeout(Duration::from_millis(200))
            .map_err(WebhookError::Listen)?
        else {
            continue;
        };
        if request
            .url()
            .starts_with(_conversations::CONVERSATION_INGRESS_PREFIX)
        {
            conversation_supervisor.dispatch(request);
            continue;
        }
        if _feedback::FeedbackIngressSupervisor::matches_path(request.url()) {
            feedback_supervisor.dispatch(request);
            continue;
        }
        let reply = if request.method() == &Method::Get
            && request.url() == crate::installation::_launch::PROBE_PATH
        {
            match crate::installation::_launch::running(address.port()) {
                Ok(proof) => HttpReply::plain(200, proof),
                Err(error) => {
                    tracing::warn!(event = "receiver_execution_unproven", error = %error);
                    HttpReply::plain(503, "receiver execution unproven\n".into())
                }
            }
        } else {
            receive_http(home, computer.as_str(), &mut request, clock())
        };
        let mut http_response = Response::from_string(reply.body).with_status_code(reply.status);
        for (name, value) in reply.headers {
            if let Ok(header) = tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()) {
                http_response = http_response.with_header(header);
            }
        }
        if let Err(error) = request.respond(http_response) {
            tracing::warn!(event = "webhook_response_failed", error = %error);
        }
    }
}

/// Apply a proven effective invocation before logging or receiver configuration reads.
/// Exec retains the listening descriptor and leaves the manager's socket intact.
pub fn prepare_activation(home: &Home) -> Result<PreparedReceiver, WebhookError> {
    use std::os::{fd::AsRawFd, unix::process::CommandExt};
    let listener = managed_listener()?;
    let address = listener.local_addr().map_err(WebhookError::Listen)?;
    if !address.ip().is_loopback() {
        return Err(WebhookError::Listen(std::io::Error::other(
            "activation socket must be loopback",
        )));
    }
    let effective = crate::installation::_launch::owned(home, address.port())
        .map_err(|e| WebhookError::Listen(std::io::Error::other(e)))?;
    let installed_port = effective.as_ref().map(|_| address.port());
    if let Some((effective, digest)) = effective
        && !effective.applied(&digest)
    {
        rustix::io::fcntl_setfd(&listener, rustix::io::FdFlags::empty())
            .map_err(|e| WebhookError::Listen(e.into()))?;
        let error = std::process::Command::new(&effective.executable)
            .args(["webhooks", "serve", "--socket-activation"])
            .envs(&effective.environment)
            .env("INSTRUKT_RECEIVER_FD", listener.as_raw_fd().to_string())
            .env("INSTRUKT_RECEIVER_APPLIED", digest)
            .exec();
        return Err(WebhookError::Listen(error));
    }
    if installed_port.is_some() {
        crate::installation::_launch::arm(home, address.port())
            .map_err(|e| WebhookError::Listen(std::io::Error::other(e)))?;
    }
    Ok(PreparedReceiver {
        listener,
        installed_port,
    })
}
fn managed_listener() -> Result<TcpListener, WebhookError> {
    let binding = if let Ok(fd) = std::env::var("INSTRUKT_RECEIVER_FD") {
        let fd = fd
            .parse::<i32>()
            .map_err(|e| WebhookError::Listen(std::io::Error::other(e)))?;
        service_binding::Binding::FileDescriptor(fd)
    } else {
        let name = if std::env::var_os("LISTEN_FDS").is_some() {
            if std::env::var("LISTEN_PID").ok().as_deref() != Some(&std::process::id().to_string())
                || std::env::var("LISTEN_FDS").ok().as_deref() != Some("1")
                || std::env::var("LISTEN_FDNAMES").ok().as_deref() != Some("instrukt")
            {
                return Err(WebhookError::Listen(std::io::Error::other(
                    "invalid service-manager socket handoff",
                )));
            }
            "fd://"
        } else {
            "fd://instrukt"
        };
        name.parse::<service_binding::Binding>()
            .map_err(|e| WebhookError::Listen(std::io::Error::other(e)))?
    };
    match service_binding::Listener::try_from(binding).map_err(WebhookError::Listen)? {
        service_binding::Listener::Tcp(listener) => Ok(listener),
        service_binding::Listener::Unix(listener) => {
            let descriptor: std::os::fd::OwnedFd = listener.into();
            Ok(TcpListener::from(descriptor))
        }
        _ => Err(WebhookError::Listen(std::io::Error::other(
            "service manager did not pass a TCP listener",
        ))),
    }
}

/// The kind of home a source path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomeKind {
    Project,
    Company,
}

impl HomeKind {
    fn as_str(self) -> &'static str {
        match self {
            HomeKind::Project => "project",
            HomeKind::Company => "company",
        }
    }
}

/// `/hooks/inbound/<kind>/<slug>/<domain>` for a project or a company home.
fn route(url: &str) -> Option<(HomeKind, ProjectSlug, String)> {
    let rest = url.strip_prefix("/hooks/inbound/")?;
    let (kind, rest) = rest.split_once('/')?;
    let kind = match kind {
        "project" => HomeKind::Project,
        "company" => HomeKind::Company,
        _ => return None,
    };
    let (slug, domain) = rest.split_once('/')?;
    if !webhook_domain(domain) {
        return None;
    }
    Some((kind, ProjectSlug::parse(slug).ok()?, domain.to_owned()))
}

/// The declaring home of one request, as read for it.
struct Declaring {
    kind: HomeKind,
    slug: ProjectSlug,
    /// The configuration holding the home's `webhooks:` declarations.
    sources: Configuration,
    /// The configuration supplying the events switch and cluster transport.
    transport: Configuration,
    secrets: SecretSource,
    /// The checkout of a project home, re-read on the writing path.
    checkout: Option<std::path::PathBuf>,
}

impl Declaring {
    fn label(&self) -> String {
        format!("{} {}", self.kind.as_str(), self.slug)
    }

    fn webhook_home(&self) -> WebhookHome {
        match self.kind {
            HomeKind::Project => WebhookHome::Project(self.slug.clone()),
            HomeKind::Company => WebhookHome::Company(self.slug.clone()),
        }
    }

    fn origin(&self) -> EventHome {
        match self.kind {
            HomeKind::Project => EventHome::Project(self.slug.clone()),
            HomeKind::Company => EventHome::Company(self.slug.clone()),
        }
    }

    fn owner(&self) -> EventHomeOwner {
        match self.kind {
            HomeKind::Project => EventHomeOwner::Unresolved,
            HomeKind::Company => EventHomeOwner::None,
        }
    }

    /// Persist a pending conversion of the declaring home's documents
    /// before publication; only a verified, valid delivery reaches it.
    /// The declaring home's configuration as a writing path reads it: an
    /// older machine-owned document is refused, never converted.
    fn require_current(
        &self,
        writing: &Home,
    ) -> Result<Configuration, instrukt_core::config::ConfigError> {
        match self.kind {
            HomeKind::Project => Configuration::load(writing, self.checkout.as_deref()),
            HomeKind::Company => {
                Configuration::load_company(writing, &self.slug)?;
                Configuration::load_global(writing)
            }
        }
    }
}

/// The declaring home of `slug`: `Err` carries the response for a home
/// that has no endpoint (404) or cannot be read (500).
fn declaring(home: &Home, kind: HomeKind, slug: ProjectSlug) -> Result<Declaring, (u16, String)> {
    let absent = || (404, "endpoint absent\n".to_owned());
    let unreadable = || {
        (
            500,
            format!(
                "{} {slug}: cannot read webhook configuration or signing reference\n",
                kind.as_str()
            ),
        )
    };
    let inspection = home.clone();
    match kind {
        HomeKind::Project => {
            let records = PublishedRecord::load_all(home).map_err(|_| unreadable())?;
            let record = records
                .iter()
                .find(|record| record.project == slug)
                .ok_or_else(absent)?;
            if !record.checkout.join("instrukt.yaml").is_file() {
                return Err(unreadable());
            }
            let config = Configuration::load(&inspection, Some(&record.checkout))
                .map_err(|_| unreadable())?;
            if !config
                .project()
                .is_ok_and(|declared| declared.as_ref() == Some(&slug))
            {
                return Err(unreadable());
            }
            Ok(Declaring {
                kind,
                transport: config.clone(),
                sources: config,
                secrets: SecretSource::Machine,
                checkout: Some(record.checkout.clone()),
                slug,
            })
        }
        HomeKind::Company => {
            // A company without a settings document, or a folder whose
            // document names another company, is no company: it has no
            // endpoint. Anything else configuration cannot read is an
            // existing home this computer cannot inspect: a failure, never
            // absence.
            let sources = match Configuration::load_company(&inspection, &slug) {
                Ok(config) => config,
                Err(
                    instrukt_core::config::ConfigError::NotACompany { .. }
                    | instrukt_core::config::ConfigError::NoLayer { .. },
                ) => {
                    return Err(absent());
                }
                Err(_) => return Err(unreadable()),
            };
            let transport = Configuration::load_global(&inspection).map_err(|_| unreadable())?;
            Ok(Declaring {
                kind,
                sources,
                transport,
                secrets: SecretSource::Company(slug.clone()),
                checkout: None,
                slug,
            })
        }
    }
}

fn header(request: &Request, name: &str) -> Option<String> {
    let mut headers = request
        .headers()
        .iter()
        .filter(|header| header.field.as_str().as_str().eq_ignore_ascii_case(name));
    let value = headers.next()?.value.as_str().to_owned();
    headers.next().is_none().then_some(value)
}

struct HttpReply {
    status: u16,
    body: String,
    headers: Vec<(&'static str, &'static str)>,
}

pub(crate) const SIGN_IN_RETURN_PREFIX: &str = "/hooks/inbound/sign-in/";
pub(crate) const SIGN_IN_METHOD_NOT_ALLOWED_BODY: &str = "GET or POST required\n";
pub(crate) const SIGN_IN_CACHE_CONTROL: &str = "no-store";
pub(crate) const SIGN_IN_REFERRER_POLICY: &str = "no-referrer";
pub(crate) const SIGN_IN_X_CONTENT_TYPE_OPTIONS: &str = "nosniff";
const SIGN_IN_RELAY_SCRIPT: &str = r#"(function(){var h=location.hash.slice(1);if(!h)return;history.replaceState(null,"",location.pathname);var s=document.getElementById("status");if(s)s.textContent="Completing sign-in return...";fetch(location.pathname,{method:"POST",credentials:"omit",referrerPolicy:"same-origin",headers:{"Content-Type":"application/x-www-form-urlencoded"},body:h}).then(function(r){if(s)s.textContent=r.ok?"Sign-in return received. You can return to your conversation.":"Sign-in return was rejected. Return to your conversation and try again.";}).catch(function(){if(s)s.textContent="Sign-in return could not be delivered. Return to your conversation and try again.";});})();"#;
const SIGN_IN_CSP: &str = "default-src 'none'; script-src 'sha256-0Hba8IHmZUrGXT8Ko+fyA1tpLjwG7c3thNJXUJZ+ndE='; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

impl HttpReply {
    fn plain(status: u16, body: String) -> Self {
        Self {
            status,
            body,
            headers: Vec::new(),
        }
    }

    fn sign_in_page() -> Self {
        Self {
            status: 200,
            body: format!(
                "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Sign-in return received</title></head><body><p id=\"status\">Sign-in return received. You can return to your conversation.</p><script>{SIGN_IN_RELAY_SCRIPT}</script></body></html>\n"
            ),
            headers: vec![
                ("Content-Type", "text/html; charset=utf-8"),
                ("Cache-Control", SIGN_IN_CACHE_CONTROL),
                ("Referrer-Policy", SIGN_IN_REFERRER_POLICY),
                ("X-Content-Type-Options", SIGN_IN_X_CONTENT_TYPE_OPTIONS),
                ("Content-Security-Policy", SIGN_IN_CSP),
            ],
        }
    }
}

const MAX_SIGN_IN_URL_BYTES: usize = 8 * 1024;
const MAX_SIGN_IN_BODY_BYTES: usize = 16 * 1024;

fn is_hex_128(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn receive_http(home: &Home, computer: &str, request: &mut Request, now: Timestamp) -> HttpReply {
    let url = request.url();
    if url.starts_with(HELPDESK_VERIFY_PREFIX) {
        let origin = header(request, "Origin");
        let sec_fetch_site = header(request, "Sec-Fetch-Site");
        let (status, headers, body) = handle_helpdesk_verify_http(
            home,
            request.method().as_str(),
            url,
            origin.as_deref(),
            sec_fetch_site.as_deref(),
            now,
        );
        return HttpReply {
            status,
            body,
            headers,
        };
    }
    if url.starts_with(SIGN_IN_RETURN_PREFIX) {
        let mut reply = receive_sign_in(home, request);
        // Every reply on the sign-in return path carries no-store, no-referrer,
        // and nosniff, including 4xx/5xx error replies, because the request URL
        // or form body may carry `code`, `state`, or `id_token`.
        if !reply
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("Cache-Control"))
        {
            reply.headers.push(("Cache-Control", SIGN_IN_CACHE_CONTROL));
        }
        if !reply
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("Referrer-Policy"))
        {
            reply
                .headers
                .push(("Referrer-Policy", SIGN_IN_REFERRER_POLICY));
        }
        if !reply
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("X-Content-Type-Options"))
        {
            reply
                .headers
                .push(("X-Content-Type-Options", SIGN_IN_X_CONTENT_TYPE_OPTIONS));
        }
        return reply;
    }
    let (status, body) = receive(home, computer, request, now);
    HttpReply::plain(status, body)
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedSignInParams {
    state: String,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
    id_token: Option<String>,
}

fn parse_sign_in_params(raw: &str) -> Result<Option<ParsedSignInParams>, &'static str> {
    if !valid_percent_encoding(raw) {
        return Err("malformed query encoding\n");
    }

    let mut state: Option<String> = None;
    let mut code: Option<String> = None;
    let mut error: Option<String> = None;
    let mut iss: Option<String> = None;
    let mut id_token: Option<String> = None;
    for (k, v) in form_urlencoded::parse(raw.as_bytes()) {
        match k.as_ref() {
            "state" => {
                if state.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                state = Some(v.into_owned());
            }
            "code" => {
                if code.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                code = Some(v.into_owned());
            }
            "error" => {
                if error.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                error = Some(v.into_owned());
            }
            "iss" => {
                if iss.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                iss = Some(v.into_owned());
            }
            "id_token" => {
                if id_token.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                id_token = Some(v.into_owned());
            }
            _ => {}
        }
    }

    let Some(state) = state else {
        return Ok(None);
    };
    if code.is_some() == error.is_some() {
        return Err("sign-in return requires exactly one of code or error\n");
    }
    if id_token.is_some() && code.is_none() {
        return Err("id_token requires code\n");
    }
    Ok(Some(ParsedSignInParams {
        state,
        code,
        error,
        iss,
        id_token,
    }))
}

pub(crate) fn ingress_origin(ingress_url: Option<&str>) -> Option<String> {
    let parsed = url::Url::parse(ingress_url?).ok()?;
    let origin = parsed.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

fn is_form_urlencoded_content_type(value: &str) -> bool {
    value
        .split(';')
        .next()
        .map(str::trim)
        .is_some_and(|media| media.eq_ignore_ascii_case("application/x-www-form-urlencoded"))
}

/// Handle `GET /hooks/inbound/sign-in/<return_id>?...` and same-origin form
/// `POST /hooks/inbound/sign-in/<return_id>` (fragment relay).
/// Never logs query, form, state, code, or `id_token`.
fn receive_sign_in(home: &Home, request: &mut Request) -> HttpReply {
    let response_mode = match request.method() {
        Method::Get => crate::mcp::SignInResponseMode::Query,
        Method::Post => crate::mcp::SignInResponseMode::Fragment,
        _ => return HttpReply::plain(405, SIGN_IN_METHOD_NOT_ALLOWED_BODY.into()),
    };
    let raw_url = request.url().to_owned();
    if raw_url.len() > MAX_SIGN_IN_URL_BYTES {
        return HttpReply::plain(400, "request too large\n".into());
    }
    let (path, query) = match raw_url.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (raw_url.as_str(), None),
    };
    let Some(return_id) = path.strip_prefix(SIGN_IN_RETURN_PREFIX) else {
        return HttpReply::plain(404, "endpoint absent\n".into());
    };
    if !is_hex_128(return_id) {
        return HttpReply::plain(404, "endpoint absent\n".into());
    }

    let inspection = home.clone();
    let (global, raw_params) = match response_mode {
        crate::mcp::SignInResponseMode::Query => {
            let Some(query) = query else {
                // Return without `state` is discarded cleanly, showing the same plain page.
                return HttpReply::sign_in_page();
            };
            (None, query.to_owned())
        }
        crate::mcp::SignInResponseMode::Fragment => {
            let global = match Configuration::load_global(&inspection) {
                Ok(config) => config,
                Err(_) => {
                    return HttpReply::plain(500, "cannot read ingress configuration\n".into());
                }
            };
            let ingress = match global.ingress() {
                Ok(ingress) => ingress,
                Err(_) => {
                    return HttpReply::plain(500, "cannot read ingress configuration\n".into());
                }
            };
            let Some(expected_origin) = ingress_origin(ingress.url.as_deref()) else {
                tracing::warn!(
                    event = "sign_in_return_post_refused",
                    status = 403,
                    reason = "origin",
                    "sign-in return POST refused"
                );
                return HttpReply::plain(403, "forbidden sign-in return origin\n".into());
            };
            if header(request, "Origin").as_deref() != Some(expected_origin.as_str()) {
                tracing::warn!(
                    event = "sign_in_return_post_refused",
                    status = 403,
                    reason = "origin",
                    "sign-in return POST refused"
                );
                return HttpReply::plain(403, "forbidden sign-in return origin\n".into());
            }
            if !header(request, "Content-Type")
                .as_deref()
                .is_some_and(is_form_urlencoded_content_type)
            {
                tracing::warn!(
                    event = "sign_in_return_post_refused",
                    status = 403,
                    reason = "media_type",
                    "sign-in return POST refused"
                );
                return HttpReply::plain(403, "unsupported sign-in return media type\n".into());
            }
            if request
                .body_length()
                .is_some_and(|len| len > MAX_SIGN_IN_BODY_BYTES)
            {
                tracing::warn!(
                    event = "sign_in_return_post_refused",
                    status = 400,
                    reason = "body_too_large",
                    "sign-in return POST refused"
                );
                return HttpReply::plain(400, "request too large\n".into());
            }
            let mut bytes = Vec::new();
            if request
                .as_reader()
                .take((MAX_SIGN_IN_BODY_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .is_err()
            {
                tracing::warn!(
                    event = "sign_in_return_post_refused",
                    status = 400,
                    reason = "unreadable_body",
                    "sign-in return POST refused"
                );
                return HttpReply::plain(400, "invalid body\n".into());
            }
            if bytes.len() > MAX_SIGN_IN_BODY_BYTES {
                tracing::warn!(
                    event = "sign_in_return_post_refused",
                    status = 400,
                    reason = "body_too_large",
                    "sign-in return POST refused"
                );
                return HttpReply::plain(400, "request too large\n".into());
            }
            let Ok(form) = String::from_utf8(bytes) else {
                tracing::warn!(
                    event = "sign_in_return_post_refused",
                    status = 400,
                    reason = "invalid_utf8",
                    "sign-in return POST refused"
                );
                return HttpReply::plain(400, "malformed form encoding\n".into());
            };
            (Some(global), form)
        }
    };

    let params = match parse_sign_in_params(&raw_params) {
        Ok(Some(params)) => params,
        Ok(None) => return HttpReply::sign_in_page(),
        Err(message) => {
            if response_mode == crate::mcp::SignInResponseMode::Fragment {
                tracing::warn!(
                    event = "sign_in_return_post_refused",
                    status = 400,
                    reason = "malformed_form",
                    "sign-in return POST refused"
                );
            }
            return HttpReply::plain(400, message.into());
        }
    };

    let state_digest = hex::encode(Sha256::digest(params.state.as_bytes()));
    let entry = crate::mcp::SignInReturnEntry {
        return_id: return_id.to_owned(),
        response_mode,
        code: params.code,
        error: params.error,
        iss: params.iss,
        id_token: params.id_token,
    };

    let global = match global {
        Some(config) => config,
        None => match Configuration::load_global(&inspection) {
            Ok(config) => config,
            Err(_) => return HttpReply::plain(500, "cannot read ingress configuration\n".into()),
        },
    };
    let stored =
        crate::mcp::SignInStore::open(&global).and_then(|store| store.store(&state_digest, &entry));
    match stored {
        Ok(crate::mcp::StoreOutcome::Stored | crate::mcp::StoreOutcome::Duplicate) => {
            HttpReply::sign_in_page()
        }
        Ok(crate::mcp::StoreOutcome::Full) => {
            HttpReply::plain(503, "sign-in capacity reached; retry shortly\n".into())
        }
        Err(_) => HttpReply::plain(502, "cluster store unavailable\n".into()),
    }
}

fn valid_percent_encoding(query: &str) -> bool {
    let bytes = query.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

fn receive(home: &Home, computer: &str, request: &mut Request, now: Timestamp) -> (u16, String) {
    let Some((kind, slug, domain)) = route(request.url()) else {
        return (404, "endpoint absent\n".into());
    };
    let declaring = match declaring(home, kind, slug) {
        Ok(declaring) => declaring,
        Err(response) => return response,
    };
    let label = declaring.label();
    let fail_config = || {
        (
            500,
            format!("{label}: cannot read webhook configuration or signing reference\n"),
        )
    };
    let sources = match declaring.sources.webhooks() {
        Ok(sources) => sources,
        Err(_) => return fail_config(),
    };
    let Some(source) = sources.get(&domain) else {
        return (404, "endpoint absent\n".into());
    };
    match declaring.transport.events_active(home) {
        Ok(true) => {}
        Ok(false) => {
            return (
                404,
                "source requires `runner.runtime` or receive-only ingress\n".into(),
            );
        }
        Err(_) => return fail_config(),
    }
    if request.method() != &Method::Post {
        return (405, "POST required; no handshake\n".into());
    }
    let Ok(protocol) = source.protocol() else {
        return fail_config();
    };
    let bytes = if protocol == WebhookProtocol::Bearer {
        let has_https_url = declaring
            .transport
            .ingress()
            .ok()
            .and_then(|ingress| ingress.url)
            .as_deref()
            .is_some_and(https_ingress_url_admitted);
        if !has_https_url {
            return (
                500,
                format!("{label}: bearer webhooks require an https ingress.url\n"),
            );
        }
        let secrets = match source.resolve(home, &declaring.secrets) {
            Ok(secrets) => secrets,
            Err(error) => return (500, format!("{label}: {error}\n")),
        };
        let authorization = header(request, "Authorization");
        if !_protocol::verify_bearer(authorization.as_deref(), &secrets) {
            return (401, "bearer token required or invalid\n".into());
        }
        if bearer_secret_conflicts(
            home,
            Some(&declaring.webhook_home()),
            &domain,
            &secrets,
            Some((&sources, &declaring.secrets)),
        ) {
            tracing::warn!(
                event = "webhook_bearer_secret_conflict",
                home = %label,
                domain = %domain,
                "refusing bearer webhook sharing secret with another webhook source"
            );
            return (
                500,
                format!(
                    "{label}: bearer token is shared with another webhook source; configure a dedicated secret\n"
                ),
            );
        }
        match _protocol::read_bounded_body(
            request.body_length(),
            request.as_reader(),
            _protocol::MAX_SIGNED_WEBHOOK_BODY_BYTES,
        ) {
            Ok(bytes) => bytes,
            Err(response) => return response,
        }
    } else {
        let secrets = match source.resolve(home, &declaring.secrets) {
            Ok(secrets) => secrets,
            Err(error) => return (500, format!("{label}: {error}\n")),
        };
        let signature = source
            .signature_header()
            .and_then(|name| header(request, name));
        let bytes = match _protocol::read_bounded_body(
            request.body_length(),
            request.as_reader(),
            _protocol::MAX_SIGNED_WEBHOOK_BODY_BYTES,
        ) {
            Ok(bytes) => bytes,
            Err(response) => return response,
        };
        if !_protocol::verify(&bytes, signature.as_deref(), &secrets, protocol) {
            return (401, "signature required or invalid\n".into());
        }
        bytes
    };
    let parsed = _protocol::decode(
        source,
        &domain,
        &bytes,
        header(request, "Content-Type").as_deref(),
        header(request, "X-GitHub-Event").as_deref(),
    );
    let Ok((event_type, data)) = parsed else {
        return (400, "malformed verified body\n".into());
    };
    let delivery = if protocol == WebhookProtocol::Github {
        header(request, "X-GitHub-Delivery").filter(|v| !v.trim().is_empty())
    } else {
        None
    };
    let identity = delivery.unwrap_or_else(|| hex::encode(Sha256::digest(&bytes)));
    let claim = occurrence_id(&[
        &domain,
        protocol.as_str(),
        declaring.kind.as_str(),
        declaring.slug.as_str(),
        &identity,
        "0",
    ]);
    let qualified = format!("{domain}:{}:{}", declaring.kind.as_str(), declaring.slug);
    let event = (|| -> Result<EventEnvelope, crate::events::EnvelopeError> {
        let kind = source.delivery_kind(
            event_type
                .strip_prefix(&format!("{domain}."))
                .unwrap_or(&event_type),
        );
        let subject = if let Some(field) = source.subject_from() {
            let mut value = &serde_json::Value::Object(data.clone());
            for component in field.split('.') {
                value = value.get(component).ok_or_else(|| {
                    crate::events::EnvelopeError::Declaration(format!(
                        "missing subject field {field}"
                    ))
                })?;
            }
            let identity = match value {
                serde_json::Value::String(text) if !text.is_empty() => text.clone(),
                serde_json::Value::Number(number) => number.to_string(),
                _ => {
                    return Err(crate::events::EnvelopeError::Declaration(
                        "subject field must be a nonempty string or number".into(),
                    ));
                }
            };
            format!("{qualified}/{}", crate::keyed::encode(&identity))
        } else {
            qualified.clone()
        };
        let mut extensions = BTreeMap::from([("inbound_verify".into(), protocol.as_str().into())]);
        if kind == instrukt_core::event_type::DeliveryKind::State {
            extensions.insert("inbound_delivery".into(), "state".into());
        }
        Ok(EventEnvelope {
            id: claim.clone(),
            event_type,
            source: computer.into(),
            subject: EventRef::new(ReferenceKind::InboundSource, &subject)?,
            time: now.try_into()?,
            data,
            home: declaring.origin(),
            home_owner: declaring.owner(),
            related: Vec::new(),
            causationid: None,
            extensions,
        })
    })();
    let event = match event {
        Ok(event) => event,
        Err(error) => {
            tracing::warn!(event="webhook_subject_invalid",error=%error);
            return (400, "invalid subject data\n".into());
        }
    };
    let result = (|| -> Result<(), crate::transport::TransportError> {
        let writing = home.opened(instrukt_core::home::Opening::Write);
        // Only a verified, valid delivery reaches the writing check.
        declaring.require_current(&writing)?;
        crate::transport::EventTransport::from_config(&declaring.transport)?
            .publish_claimed(&event, &claim)?;
        Ok(())
    })();
    match result {
        Ok(()) => (202, "accepted\n".into()),
        Err(error) => {
            tracing::warn!(event = "webhook_relay_failed", error = %error);
            (502, "cluster publication failed; retry delivery\n".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};

    use super::{
        HttpReply, ParsedSignInParams, SIGN_IN_CSP, SIGN_IN_RELAY_SCRIPT, ingress_origin,
        is_form_urlencoded_content_type, parse_sign_in_params, route,
    };

    #[test]
    fn route_ends_at_the_declared_domain() {
        assert!(route("/hooks/inbound/project/fork/erp/extra").is_none());
        assert!(route("/hooks/inbound/project/fork/erp?key=value").is_none());
    }

    #[test]
    fn route_names_only_supported_home_kinds() {
        assert!(route("/hooks/inbound/person/fork/erp").is_none());
    }

    #[test]
    fn sign_in_page_csp_matches_inline_relay_script_sha256() {
        let digest = Sha256::digest(SIGN_IN_RELAY_SCRIPT.as_bytes());
        let expected_token = format!(
            "'sha256-{}'",
            base64::engine::general_purpose::STANDARD.encode(digest)
        );
        let reply = HttpReply::sign_in_page();
        assert_eq!(reply.status, 200);
        assert!(
            reply
                .body
                .contains(&format!("<script>{SIGN_IN_RELAY_SCRIPT}</script>"))
        );
        assert!(
            SIGN_IN_CSP.contains(&expected_token),
            "SIGN_IN_CSP {SIGN_IN_CSP:?} must authorize {expected_token}"
        );
        assert!(
            reply
                .headers
                .iter()
                .any(|(k, v)| *k == "Content-Security-Policy" && *v == SIGN_IN_CSP)
        );
        assert!(
            reply
                .headers
                .iter()
                .any(|(k, v)| *k == "X-Content-Type-Options" && *v == "nosniff")
        );
    }

    #[test]
    fn parse_sign_in_params_accepts_code_with_id_token_and_ignores_unknown_fields() {
        let parsed = parse_sign_in_params(
            "state=st1&code=cd1&id_token=eyJ.eyJ.sig&iss=https%3A%2F%2Fid.example&session_state=ignored",
        )
        .expect("valid params");
        assert_eq!(
            parsed,
            Some(ParsedSignInParams {
                state: "st1".to_owned(),
                code: Some("cd1".to_owned()),
                error: None,
                iss: Some("https://id.example".to_owned()),
                id_token: Some("eyJ.eyJ.sig".to_owned()),
            })
        );
    }

    #[test]
    fn parse_sign_in_params_returns_none_when_state_is_absent() {
        assert_eq!(parse_sign_in_params("code=cd1").expect("no state"), None);
        assert_eq!(parse_sign_in_params("").expect("empty"), None);
    }

    #[test]
    fn parse_sign_in_params_rejects_id_token_with_error_only() {
        assert!(
            parse_sign_in_params("state=st1&error=access_denied&id_token=eyJ.eyJ.sig").is_err()
        );
    }

    #[test]
    fn parse_sign_in_params_rejects_both_code_and_error() {
        assert!(parse_sign_in_params("state=st1&code=cd1&error=access_denied").is_err());
    }

    #[test]
    fn parse_sign_in_params_rejects_missing_code_and_error() {
        assert!(parse_sign_in_params("state=st1").is_err());
    }

    #[test]
    fn parse_sign_in_params_rejects_repeated_id_token() {
        assert!(parse_sign_in_params("state=st1&code=cd1&id_token=a&id_token=b").is_err());
    }

    #[test]
    fn parse_sign_in_params_rejects_malformed_percent_encoding() {
        assert!(parse_sign_in_params("state=st1&code=cd%ZZ").is_err());
    }

    #[test]
    fn ingress_origin_extracts_scheme_host_port_and_drops_path() {
        assert_eq!(
            ingress_origin(Some("https://ingress.example:8443/prefix?a=b")),
            Some("https://ingress.example:8443".to_owned())
        );
    }

    #[test]
    fn ingress_origin_returns_none_for_invalid_url() {
        assert_eq!(ingress_origin(Some("not-a-url")), None);
    }

    #[test]
    fn form_urlencoded_content_type_accepts_case_insensitive_with_charset() {
        assert!(is_form_urlencoded_content_type(
            "Application/X-WWW-Form-Urlencoded; charset=utf-8"
        ));
    }

    #[test]
    fn form_urlencoded_content_type_rejects_json() {
        assert!(!is_form_urlencoded_content_type("application/json"));
    }
}
