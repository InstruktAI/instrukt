//! Signed, project- and company-scoped loopback intake. Acceptance ends at
//! cluster append.
mod _admission;
mod _conversations;
mod _feedback;
mod _github;
mod _helpdesk;
mod _http;
mod _protocol;

use std::collections::{BTreeMap, HashMap};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http::Method;
use instrukt_core::config::{
    Configuration, Ingress, SecretSource, SigningSecrets, WebhookHome, WebhookProtocol,
    WebhookSource, WebhookSources, company_homes, webhook_domain,
};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::machine_id;
use instrukt_core::publication::PublishedRecord;
use jiff::Timestamp;
use sha2::{Digest, Sha256};

use crate::events::{
    EventEnvelope, EventHome, EventHomeOwner, EventRef, ReferenceKind, occurrence_id,
};

use _admission::BoundedAdmission;
use _http::{BODY_DEADLINE, BodyRefusal, Connections, Reply, Request};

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
    let mut demand = false;
    let mut invalid = None;
    for record in PublishedRecord::load_all(home)? {
        let declaration = (|| -> Result<bool, String> {
            let config = Configuration::load(&inspection, Some(&record.checkout))
                .map_err(|_| "cannot read webhook configuration".to_owned())?;
            let sources = config.webhooks().map_err(|error| error.to_string())?;
            admit_home_sources(
                home,
                &ingress,
                &WebhookHome::Project(record.project.clone()),
                &sources,
                &SecretSource::Machine,
            )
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
            let has_sources = admit_home_sources(
                home,
                &ingress,
                &WebhookHome::Company(name.clone()),
                &sources,
                &SecretSource::Company(name.clone()),
            )?;
            let has_public_visitors = config.connectors().is_ok_and(|conns| {
                conns
                    .iter()
                    .any(|c| c.admit == instrukt_core::config::ConnectorAdmit::PublicVisitors)
            });
            Ok(has_sources || has_public_visitors)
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
    let receiver = Receiver {
        conversations: _conversations::ConversationIngressSupervisor::new(
            home.clone(),
            computer.as_str().to_owned(),
            Arc::clone(&clock),
            conversation_intake,
            meter,
        ),
        feedback: _feedback::FeedbackIngressSupervisor::new(home.clone()),
        webhooks: BoundedAdmission::new(
            "webhook",
            MAX_CONCURRENT_WEBHOOK_REQUESTS,
            WEBHOOK_DRAIN_BUDGET,
        ),
        intake: Arc::new(WebhookIntake {
            home: home.clone(),
            computer: computer.as_str().to_owned(),
            clock,
            turns: SourceTurns::default(),
        }),
        port: address.port(),
    };
    instrukt_outside::runtime::block_on(receiver.serve(listener, shutdown))
        .map_err(WebhookError::Listen)?
}

/// Requests handled at a time besides conversations and feedback, which have
/// bounds of their own; further ones wait for their turn. At its largest a
/// body is held in memory whole, so this bounds that memory too.
const MAX_CONCURRENT_WEBHOOK_REQUESTS: usize = 32;

/// How long a receiver that stops waits for the requests it has taken: for a
/// body that may still arrive, and for its publication.
const WEBHOOK_DRAIN_BUDGET: Duration = BODY_DEADLINE.saturating_add(Duration::from_secs(10));

/// How often the receiver looks whether it is still the ingress.
const PLACEMENT_INTERVAL: Duration = Duration::from_millis(200);

/// The routes of one running receiver, each with its own bound.
struct Receiver {
    conversations: _conversations::ConversationIngressSupervisor,
    feedback: _feedback::FeedbackIngressSupervisor,
    webhooks: BoundedAdmission,
    intake: Arc<WebhookIntake>,
    port: u16,
}

impl Receiver {
    /// Serves until it is told to stop, the ingress moves to another computer
    /// or the listener fails; then lets the requests it has taken finish.
    async fn serve(
        self,
        listener: TcpListener,
        shutdown: Option<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<(), WebhookError> {
        listener
            .set_nonblocking(true)
            .map_err(WebhookError::Listen)?;
        let listener = tokio::net::TcpListener::from_std(listener).map_err(WebhookError::Listen)?;
        let receiver = Arc::new(self);
        let mut connections = Connections::new({
            let receiver = Arc::clone(&receiver);
            Arc::new(move |request| receiver.dispatch(request))
        });
        tracing::info!(
            event = "webhooks_listening",
            port = receiver.port,
            "signed webhook receiver ready on loopback"
        );
        let ended = tokio::select! {
            biased;
            () = told_to_stop(shutdown) => Ok(()),
            () = receiver.ingress_moved() => Err(WebhookError::Placement),
            error = connections.accept_from(&listener) => Err(WebhookError::Listen(error)),
        };
        // What connects from here on waits for the next receiver.
        drop(listener);
        connections.take_no_more();
        tokio::join!(
            receiver.conversations.shutdown_and_drain(),
            receiver.feedback.shutdown_and_drain(),
            receiver.webhooks.shutdown_and_drain(),
        );
        connections.finish().await;
        ended
    }

    fn dispatch(&self, request: Request) {
        if request
            .url()
            .starts_with(_conversations::CONVERSATION_INGRESS_PREFIX)
        {
            self.conversations.dispatch(request);
        } else if _feedback::FeedbackIngressSupervisor::matches_path(request.url()) {
            self.feedback.dispatch(request);
        } else if request.method() == Method::GET
            && request.url() == crate::installation::_launch::PROBE_PATH
        {
            // It proves the process is there, so it waits for no other request.
            tokio::spawn(prove_execution(request, self.port));
        } else {
            self.webhooks
                .run_when_free(receive_http(Arc::clone(&self.intake), request));
        }
    }

    /// Returns once a valid configuration names another computer, also when no
    /// requests arrive.
    async fn ingress_moved(&self) {
        loop {
            let home = self.intake.home.clone();
            let ingress = tokio::task::spawn_blocking(move || {
                Configuration::load_global(&home).and_then(|config| config.ingress())
            });
            match ingress.await {
                Ok(Ok(current)) if current.computer.as_str() != self.intake.computer => return,
                Ok(Ok(_)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(event = "webhook_configuration_invalid", error = %error);
                }
                Err(error) => {
                    tracing::warn!(event = "webhook_configuration_unread", error = %error);
                }
            }
            tokio::time::sleep(PLACEMENT_INTERVAL).await;
        }
    }
}

async fn told_to_stop(shutdown: Option<tokio::sync::watch::Receiver<bool>>) {
    if let Some(mut shutdown) = shutdown
        && shutdown.wait_for(|stop| *stop).await.is_ok()
    {
        return;
    }
    std::future::pending().await
}

async fn prove_execution(request: Request, port: u16) {
    let proof =
        blocking(move || crate::installation::_launch::running(port).map_err(|e| e.to_string()));
    let reply = match proof.await {
        Ok(Ok(proof)) => Reply::plain(200, proof),
        Ok(Err(error)) => {
            tracing::warn!(event = "receiver_execution_unproven", error = %error);
            Reply::plain(503, "receiver execution unproven\n")
        }
        Err(failed) => failed,
    };
    request.respond(reply, RESPONSE_FAILED_EVENT);
}

const RESPONSE_FAILED_EVENT: &str = "webhook_response_failed";

/// Runs `work`, which reads files or waits for a store, off the threads that
/// serve the connections. Work that fails to return is a `500`.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Reply> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        // A panic's own text may quote the request.
        tracing::error!(event = "webhook_work_failed", panicked = error.is_panic());
        Reply::plain(500, "")
    })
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

/// Evaluate ingress admission for one declaring home's webhook sources using
/// the configuration context's single admission contract. An inadmissible
/// bearer source does not prevent sibling signed sources in the same home from
/// supplying receiver demand; a signed source error continues failing the home
/// as before.
fn admit_home_sources(
    home: &Home,
    ingress: &Ingress,
    webhook_home: &WebhookHome,
    sources: &WebhookSources,
    secret_source: &SecretSource,
) -> Result<bool, String> {
    let mut has_admitted = false;
    let mut bearer_error = None;
    for (domain, source) in sources {
        match source.admit_on_ingress(
            home,
            ingress,
            Some(webhook_home),
            domain,
            secret_source,
            Some((sources, secret_source)),
        ) {
            Ok(_) => has_admitted = true,
            Err(error) if source.protocol().ok() == Some(WebhookProtocol::Bearer) => {
                tracing::warn!(
                    event = "webhook_declaration_unreadable",
                    home = ?webhook_home,
                    domain = %domain,
                    error = %error
                );
                if bearer_error.is_none() {
                    bearer_error = Some(error.to_string());
                }
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    if has_admitted {
        Ok(true)
    } else if let Some(detail) = bearer_error {
        Err(detail)
    } else {
        Ok(false)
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

pub(crate) const SIGN_IN_RETURN_PREFIX: &str = "/hooks/inbound/sign-in/";
pub(crate) const SIGN_IN_METHOD_NOT_ALLOWED_BODY: &str = "GET or POST required\n";
pub(crate) const SIGN_IN_CACHE_CONTROL: &str = "no-store";
pub(crate) const SIGN_IN_REFERRER_POLICY: &str = "no-referrer";
pub(crate) const SIGN_IN_X_CONTENT_TYPE_OPTIONS: &str = "nosniff";
const SIGN_IN_RELAY_SCRIPT: &str = r#"(function(){var h=location.hash.slice(1);if(!h)return;history.replaceState(null,"",location.pathname);var s=document.getElementById("status");if(s)s.textContent="Completing sign-in return...";fetch(location.pathname,{method:"POST",credentials:"omit",referrerPolicy:"same-origin",headers:{"Content-Type":"application/x-www-form-urlencoded"},body:h}).then(function(r){if(s)s.textContent=r.ok?"Sign-in return received. You can return to your conversation.":"Sign-in return was rejected. Return to your conversation and try again.";}).catch(function(){if(s)s.textContent="Sign-in return could not be delivered. Return to your conversation and try again.";});})();"#;
const SIGN_IN_CSP: &str = "default-src 'none'; script-src 'sha256-0Hba8IHmZUrGXT8Ko+fyA1tpLjwG7c3thNJXUJZ+ndE='; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn sign_in_page() -> Reply {
    Reply {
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

const MAX_SIGN_IN_URL_BYTES: usize = 8 * 1024;
const MAX_SIGN_IN_BODY_BYTES: usize = 16 * 1024;

fn is_hex_128(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What every request besides conversations and feedback is handled with.
struct WebhookIntake {
    home: Home,
    computer: String,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    turns: SourceTurns,
}

async fn receive_http(intake: Arc<WebhookIntake>, mut request: Request) {
    let reply = if request.url().starts_with(HELPDESK_VERIFY_PREFIX) {
        receive_verification(&intake, &request).await
    } else if request.url().starts_with(SIGN_IN_RETURN_PREFIX) {
        let mut reply = receive_sign_in(&intake.home, &mut request)
            .await
            .unwrap_or_else(|failed| failed);
        // Every reply on the sign-in return path carries no-store, no-referrer,
        // and nosniff, including 4xx/5xx error replies, because the request URL
        // or form body may carry `code`, `state`, or `id_token`.
        for (name, value) in [
            ("Cache-Control", SIGN_IN_CACHE_CONTROL),
            ("Referrer-Policy", SIGN_IN_REFERRER_POLICY),
            ("X-Content-Type-Options", SIGN_IN_X_CONTENT_TYPE_OPTIONS),
        ] {
            if !reply
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case(name))
            {
                reply.headers.push((name, value));
            }
        }
        reply
    } else {
        receive(&intake, &mut request)
            .await
            .unwrap_or_else(|refused| refused)
    };
    request.respond(reply, RESPONSE_FAILED_EVENT);
}

async fn receive_verification(intake: &WebhookIntake, request: &Request) -> Reply {
    let home = intake.home.clone();
    let now = (intake.clock)();
    let method = request.method().clone();
    let url = request.url().to_owned();
    let origin = request.header("Origin");
    let sec_fetch_site = request.header("Sec-Fetch-Site");
    blocking(move || {
        let (status, headers, body) = handle_helpdesk_verify_http(
            &home,
            method.as_str(),
            &url,
            origin.as_deref(),
            sec_fetch_site.as_deref(),
            now,
        );
        Reply {
            status,
            body,
            headers,
        }
    })
    .await
    .unwrap_or_else(|failed| failed)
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

/// Why a form is not taken as a sign-in return, whatever it carries.
#[derive(Debug, PartialEq, Eq)]
enum FormRefusal {
    Origin,
    MediaType,
    TooLarge,
}

impl FormRefusal {
    fn reply(self) -> Reply {
        match self {
            Self::Origin => refused_return(403, "origin", "forbidden sign-in return origin\n"),
            Self::MediaType => {
                refused_return(403, "media_type", "unsupported sign-in return media type\n")
            }
            Self::TooLarge => refused_return(400, "body_too_large", "request too large\n"),
        }
    }
}

/// Answers a refused form. The log record names the refusal alone: nothing of
/// the request, which may carry `code`, `state` or `id_token`, is at hand here.
fn refused_return(status: u16, reason: &'static str, message: &'static str) -> Reply {
    tracing::warn!(
        event = "sign_in_return_post_refused",
        status,
        reason,
        "sign-in return POST refused"
    );
    Reply::plain(status, message)
}

/// Admits a form only from the return page this ingress itself serves, as a
/// browser names its `origin`, and only within what a return may take.
/// Without an ingress URL no page is that one, so no form is admitted.
fn admit_return_form(
    ingress_url: Option<&str>,
    origin: Option<&str>,
    content_type: Option<&str>,
    length: Option<usize>,
) -> Result<(), FormRefusal> {
    let own = ingress_origin(ingress_url).ok_or(FormRefusal::Origin)?;
    if origin != Some(own.as_str()) {
        return Err(FormRefusal::Origin);
    }
    if !content_type.is_some_and(is_form_urlencoded_content_type) {
        return Err(FormRefusal::MediaType);
    }
    if length.is_some_and(|length| length > MAX_SIGN_IN_BODY_BYTES) {
        return Err(FormRefusal::TooLarge);
    }
    Ok(())
}

/// Handle `GET /hooks/inbound/sign-in/<return_id>?...` and same-origin form
/// `POST /hooks/inbound/sign-in/<return_id>` (fragment relay).
/// Never logs query, form, state, code, or `id_token`.
async fn receive_sign_in(home: &Home, request: &mut Request) -> Result<Reply, Reply> {
    let response_mode = match *request.method() {
        Method::GET => crate::mcp::SignInResponseMode::Query,
        Method::POST => crate::mcp::SignInResponseMode::Fragment,
        _ => return Ok(Reply::plain(405, SIGN_IN_METHOD_NOT_ALLOWED_BODY)),
    };
    let raw_url = request.url().to_owned();
    if raw_url.len() > MAX_SIGN_IN_URL_BYTES {
        return Ok(Reply::plain(400, "request too large\n"));
    }
    let (path, query) = match raw_url.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (raw_url.as_str(), None),
    };
    let Some(return_id) = path.strip_prefix(SIGN_IN_RETURN_PREFIX) else {
        return Ok(Reply::plain(404, "endpoint absent\n"));
    };
    if !is_hex_128(return_id) {
        return Ok(Reply::plain(404, "endpoint absent\n"));
    }

    let raw_params = match response_mode {
        crate::mcp::SignInResponseMode::Query => {
            let Some(query) = query else {
                // Return without `state` is discarded cleanly, showing the same plain page.
                return Ok(sign_in_page());
            };
            query.to_owned()
        }
        crate::mcp::SignInResponseMode::Fragment => read_return_form(home, request).await?,
    };

    let params = match parse_sign_in_params(&raw_params) {
        Ok(Some(params)) => params,
        Ok(None) => return Ok(sign_in_page()),
        Err(message) => {
            if response_mode == crate::mcp::SignInResponseMode::Fragment {
                return Ok(refused_return(400, "malformed_form", message));
            }
            return Ok(Reply::plain(400, message));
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
    let home = home.clone();
    blocking(move || keep_return(&home, &state_digest, &entry)).await
}

fn unreadable_ingress() -> Reply {
    Reply::plain(500, "cannot read ingress configuration\n")
}

/// The form of a return that the page of this ingress sent.
async fn read_return_form(home: &Home, request: &mut Request) -> Result<String, Reply> {
    let inspection = home.clone();
    let ingress = blocking(move || {
        Configuration::load_global(&inspection).and_then(|config| config.ingress())
    })
    .await?
    .map_err(|_| unreadable_ingress())?;
    admit_return_form(
        ingress.url.as_deref(),
        request.header("Origin").as_deref(),
        request.header("Content-Type").as_deref(),
        request.body_length(),
    )
    .map_err(FormRefusal::reply)?;
    let form = request
        .read_body(MAX_SIGN_IN_BODY_BYTES, BODY_DEADLINE)
        .await
        .map_err(|refusal| match refusal {
            BodyRefusal::TooLarge => FormRefusal::TooLarge.reply(),
            BodyRefusal::Unreadable => refused_return(400, "unreadable_body", "invalid body\n"),
            BodyRefusal::TimedOut => refused_return(408, "body_timed_out", BODY_TIMED_OUT),
        })?;
    String::from_utf8(form.into())
        .map_err(|_| refused_return(400, "invalid_utf8", "malformed form encoding\n"))
}

const BODY_TIMED_OUT: &str = "request body timed out\n";

/// Keeps `entry` for the sign-in that waits for it. The store takes the first
/// one for a state, so returns that arrive together need no order here.
fn keep_return(home: &Home, state_digest: &str, entry: &crate::mcp::SignInReturnEntry) -> Reply {
    let Ok(global) = Configuration::load_global(home) else {
        return unreadable_ingress();
    };
    let stored =
        crate::mcp::SignInStore::open(&global).and_then(|store| store.store(state_digest, entry));
    match stored {
        Ok(crate::mcp::StoreOutcome::Stored | crate::mcp::StoreOutcome::Duplicate) => {
            sign_in_page()
        }
        Ok(crate::mcp::StoreOutcome::Full) => {
            Reply::plain(503, "sign-in capacity reached; retry shortly\n")
        }
        Err(_) => Reply::plain(502, "cluster store unavailable\n"),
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

/// Gives the deliveries of one source their turn. The time the receiver stamps
/// on a delivery decides which pending state is the newest, so it is taken and
/// published for one delivery of a source after the other, in the order their
/// bodies were received. Sources do not wait for each other.
#[derive(Default)]
struct SourceTurns(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl SourceTurns {
    /// Waits for the next turn of the declared `source`, which lasts as long
    /// as the returned guard.
    async fn next(&self, source: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let turn = {
            let mut turns = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(turns.entry(source.to_owned()).or_default())
        };
        turn.lock_owned().await
    }
}

/// The declared source a request names, as read for that request.
struct RequestedSource {
    declaring: Declaring,
    domain: String,
    source: WebhookSource,
    protocol: WebhookProtocol,
    secrets: SigningSecrets,
}

/// The header lines of a delivery that its protocol reads.
struct DeliveryHeaders {
    signature: Option<String>,
    content_type: Option<String>,
    github_event: Option<String>,
    github_delivery: Option<String>,
}

async fn receive(intake: &WebhookIntake, request: &mut Request) -> Result<Reply, Reply> {
    let requested = blocking({
        let home = intake.home.clone();
        let url = request.url().to_owned();
        let method = request.method().clone();
        let authorization = request.header("Authorization");
        move || requested_source(&home, &url, &method, authorization.as_deref())
    })
    .await?
    .map_err(|(status, body)| Reply::plain(status, body))?;
    let headers = DeliveryHeaders {
        signature: requested
            .source
            .signature_header()
            .and_then(|name| request.header(name)),
        content_type: request.header("Content-Type"),
        github_event: request.header("X-GitHub-Event"),
        github_delivery: request.header("X-GitHub-Delivery"),
    };
    let bytes = request
        .read_body(_protocol::MAX_SIGNED_WEBHOOK_BODY_BYTES, BODY_DEADLINE)
        .await
        .map_err(|refusal| match refusal {
            BodyRefusal::TooLarge => Reply::plain(413, "payload too large\n"),
            BodyRefusal::Unreadable => Reply::plain(400, "invalid body\n"),
            BodyRefusal::TimedOut => Reply::plain(408, BODY_TIMED_OUT),
        })?;

    let _turn = intake.turns.next(&requested.qualified()).await;
    let now = (intake.clock)();
    let home = intake.home.clone();
    let computer = intake.computer.clone();
    let (status, body) =
        blocking(move || accept(&home, &computer, &requested, &headers, &bytes, now)).await?;
    Ok(Reply::plain(status, body))
}

/// The source `url` names, once it is declared here and takes this request;
/// `Err` carries the refusal. A bearer token is settled here, before the body
/// is read.
fn requested_source(
    home: &Home,
    url: &str,
    method: &Method,
    authorization: Option<&str>,
) -> Result<RequestedSource, (u16, String)> {
    let Some((kind, slug, domain)) = route(url) else {
        return Err((404, "endpoint absent\n".into()));
    };
    let declaring = declaring(home, kind, slug)?;
    let label = declaring.label();
    let fail_config = || {
        (
            500,
            format!("{label}: cannot read webhook configuration or signing reference\n"),
        )
    };
    let sources = declaring.sources.webhooks().map_err(|_| fail_config())?;
    let Some(source) = sources.get(&domain) else {
        return Err((404, "endpoint absent\n".into()));
    };
    match declaring.transport.events_active(home) {
        Ok(true) => {}
        Ok(false) => {
            return Err((
                404,
                "source requires `runner.runtime` or receive-only ingress\n".into(),
            ));
        }
        Err(_) => return Err(fail_config()),
    }
    if method != Method::POST {
        return Err((405, "POST required; no handshake\n".into()));
    }
    let protocol = source.protocol().map_err(|_| fail_config())?;
    let ingress = (protocol == WebhookProtocol::Bearer)
        .then(|| declaring.transport.ingress().ok())
        .flatten();
    let secrets = source
        .resolve_on_ingress(home, ingress.as_ref(), &declaring.secrets)
        .map_err(|error| (500, format!("{label}: {error}\n")))?;
    if protocol == WebhookProtocol::Bearer {
        if !_protocol::verify_bearer(authorization, &secrets) {
            return Err((401, "bearer token required or invalid\n".into()));
        }
        if let Err(error) = source.check_bearer_uniqueness(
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
            return Err((500, format!("{label}: {error}\n")));
        }
    }
    Ok(RequestedSource {
        source: source.clone(),
        declaring,
        domain,
        protocol,
        secrets,
    })
}

impl RequestedSource {
    /// The source's identity across homes and domains.
    fn qualified(&self) -> String {
        format!(
            "{}:{}:{}",
            self.domain,
            self.declaring.kind.as_str(),
            self.declaring.slug
        )
    }
}

/// Verifies, decodes and publishes one delivery, received whole as `bytes`.
fn accept(
    home: &Home,
    computer: &str,
    requested: &RequestedSource,
    headers: &DeliveryHeaders,
    bytes: &[u8],
    now: Timestamp,
) -> (u16, String) {
    let RequestedSource {
        declaring,
        domain,
        source,
        protocol,
        secrets,
    } = requested;
    let protocol = *protocol;
    if protocol != WebhookProtocol::Bearer
        && !_protocol::verify(bytes, headers.signature.as_deref(), secrets, protocol)
    {
        return (401, "signature required or invalid\n".into());
    }
    let parsed = _protocol::decode(
        source,
        domain,
        bytes,
        headers.content_type.as_deref(),
        headers.github_event.as_deref(),
    );
    let Ok((event_type, data)) = parsed else {
        return (400, "malformed verified body\n".into());
    };
    let delivery = headers
        .github_delivery
        .clone()
        .filter(|id| protocol == WebhookProtocol::Github && !id.trim().is_empty());
    let identity = delivery.unwrap_or_else(|| hex::encode(Sha256::digest(bytes)));
    let claim = occurrence_id(&[
        domain,
        protocol.as_str(),
        declaring.kind.as_str(),
        declaring.slug.as_str(),
        &identity,
        "0",
    ]);
    let qualified = requested.qualified();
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
        FormRefusal, MAX_SIGN_IN_BODY_BYTES, ParsedSignInParams, SIGN_IN_CSP, SIGN_IN_RELAY_SCRIPT,
        admit_return_form, ingress_origin, is_form_urlencoded_content_type, parse_sign_in_params,
        route, sign_in_page,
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
        let reply = sign_in_page();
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

    const INGRESS: Option<&str> = Some("https://ingress.example/base");
    const FORM: Option<&str> = Some("application/x-www-form-urlencoded");

    /// What becomes of a short form a page of `origin` sends to [`INGRESS`].
    fn sent_from(origin: Option<&str>) -> Result<(), FormRefusal> {
        admit_return_form(INGRESS, origin, FORM, Some(20))
    }

    #[test]
    fn a_return_form_of_the_ingress_page_is_admitted() {
        assert_eq!(sent_from(Some("https://ingress.example")), Ok(()));
    }

    #[test]
    fn a_return_form_of_another_site_is_refused() {
        assert_eq!(
            sent_from(Some("https://evil.example")),
            Err(FormRefusal::Origin)
        );
    }

    #[test]
    fn a_return_form_of_a_page_that_hides_its_origin_is_refused() {
        assert_eq!(sent_from(Some("null")), Err(FormRefusal::Origin));
    }

    #[test]
    fn a_return_form_that_names_no_origin_is_refused() {
        assert_eq!(sent_from(None), Err(FormRefusal::Origin));
    }

    #[test]
    fn without_an_ingress_url_a_form_that_names_no_origin_is_refused() {
        assert_eq!(
            admit_return_form(None, None, FORM, Some(20)),
            Err(FormRefusal::Origin)
        );
    }

    #[test]
    fn a_return_sent_as_json_is_refused() {
        assert_eq!(
            admit_return_form(
                INGRESS,
                Some("https://ingress.example"),
                Some("application/json"),
                Some(20)
            ),
            Err(FormRefusal::MediaType)
        );
    }

    #[test]
    fn a_return_form_that_declares_more_than_the_limit_is_refused() {
        assert_eq!(
            admit_return_form(
                INGRESS,
                Some("https://ingress.example"),
                FORM,
                Some(MAX_SIGN_IN_BODY_BYTES + 1)
            ),
            Err(FormRefusal::TooLarge)
        );
    }
}
