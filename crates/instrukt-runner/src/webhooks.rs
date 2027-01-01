//! Signed, project- and company-scoped loopback intake. Acceptance ends at
//! cluster append.
mod _admission;
mod _conversations;
mod _feedback;
mod _github;
mod _helpdesk;
mod _http;
mod _protocol;
mod _sign_in;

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

pub(crate) use _sign_in::{
    SIGN_IN_CACHE_CONTROL, SIGN_IN_METHOD_NOT_ALLOWED_BODY, SIGN_IN_REFERRER_POLICY,
    SIGN_IN_RETURN_PREFIX,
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
        _sign_in::receive(&intake.home, &mut request).await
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

const BODY_TIMED_OUT: &str = "request body timed out\n";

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
    use super::route;

    #[test]
    fn route_ends_at_the_declared_domain() {
        assert!(route("/hooks/inbound/project/fork/erp/extra").is_none());
        assert!(route("/hooks/inbound/project/fork/erp?key=value").is_none());
    }

    #[test]
    fn route_names_only_supported_home_kinds() {
        assert!(route("/hooks/inbound/person/fork/erp").is_none());
    }
}
