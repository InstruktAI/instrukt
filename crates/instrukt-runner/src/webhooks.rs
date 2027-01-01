//! The loopback receiver on the ingress computer. A webhook delivery is stored
//! unread for the reacting computer, which verifies it ([`WebhookIntake`]).
mod _admission;
mod _conversations;
mod _feedback;
mod _github;
mod _helpdesk;
mod _http;
mod _intake;
mod _protocol;
mod _queue;
mod _refusals;
mod _sign_in;

use std::net::TcpListener;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_nats::jetstream::ErrorCode;
use http::Method;
use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use instrukt_core::machine::machine_id;
use jiff::Timestamp;

use crate::transport::{EventTransport, NatsClient};

use _admission::BoundedAdmission;
use _http::{BODY_DEADLINE, BodyRefusal, Connections, Reply, Request};
use _queue::{Address, MAX_ENTRY_BYTES};

pub(crate) use _sign_in::SIGN_IN_RETURN_PREFIX;

pub(crate) use _intake::{status, unready};
pub(crate) use _queue::{install as install_intake, missing as missing_intake};

pub use _github::{GithubView, github_view};
pub use _helpdesk::{
    HELPDESK_VERIFY_PREFIX, handle_helpdesk_verify_http, handle_helpdesk_verify_request,
    publish_verification_trigger_best_effort,
};
pub use _intake::{Pass, WebhookIntake};

#[derive(Debug, thiserror::Error)]
pub enum WebhookError {
    #[error(transparent)]
    Config(#[from] instrukt_core::config::ConfigError),
    #[error(transparent)]
    Machine(#[from] instrukt_core::machine::MachineError),
    #[error("this computer is not the configured ingress")]
    Placement,
    #[error(
        "this ingress has nothing to serve: set `runner.runtime`, or name the computer that reacts in `ingress.reactions`"
    )]
    Inactive,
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
        return Err(WebhookError::Inactive);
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
        intake: Arc::new(Intake {
            home: home.clone(),
            computer: computer.as_str().to_owned(),
            clock,
            queue: Mutex::new(None),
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
    intake: Arc<Intake>,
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
            "webhook receiver ready on loopback"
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

/// What every request besides conversations and feedback is handled with.
struct Intake {
    home: Home,
    computer: String,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    /// The endpoint the intake queue is on, once it was reached.
    queue: Mutex<Option<NatsClient>>,
}

async fn receive_http(intake: Arc<Intake>, mut request: Request) {
    let reply = if request.url().starts_with(HELPDESK_VERIFY_PREFIX) {
        receive_verification(&intake, &request).await
    } else if request.url().starts_with(SIGN_IN_RETURN_PREFIX) {
        _sign_in::receive(&intake.home, &mut request).await
    } else {
        receive_delivery(Arc::clone(&intake), &mut request)
            .await
            .unwrap_or_else(|refused| refused)
    };
    request.respond(reply, RESPONSE_FAILED_EVENT);
}

async fn receive_verification(intake: &Intake, request: &Request) -> Reply {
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

const BODY_TIMED_OUT: &str = "request body timed out\n";

/// What every method but `POST` is answered on a delivery address. Installation
/// recognizes the receiver by it.
pub(crate) const DELIVERY_METHOD_NOT_ALLOWED_BODY: &str = "POST required; no handshake\n";

/// Stores a delivery whose address has the right form, unread. The answer
/// depends on the form, the transfer and the storage alone: it tells nobody
/// which homes or sources exist.
async fn receive_delivery(intake: Arc<Intake>, request: &mut Request) -> Result<Reply, Reply> {
    let address =
        Address::of_url(request.url()).ok_or_else(|| Reply::plain(404, "endpoint absent\n"))?;
    if request.method() != Method::POST {
        return Err(Reply::plain(405, DELIVERY_METHOD_NOT_ALLOWED_BODY));
    }
    let mut entry = _queue::entry_head(&address, request.headers())
        .map_err(|_| Reply::plain(400, "invalid headers\n"))?;
    let too_large = || Reply::plain(413, "payload too large\n");
    let room = MAX_ENTRY_BYTES
        .checked_sub(entry.len())
        .ok_or_else(too_large)?;
    let body = request
        .read_body(room, BODY_DEADLINE)
        .await
        .map_err(|refusal| match refusal {
            BodyRefusal::TooLarge => too_large(),
            BodyRefusal::Unreadable => Reply::plain(400, "invalid body\n"),
            BodyRefusal::TimedOut => Reply::plain(408, BODY_TIMED_OUT),
        })?;
    entry.extend_from_slice(&body);
    blocking(move || intake.store(entry))
        .await?
        .map_err(|error| {
            tracing::warn!(event = "webhook_not_stored", %error);
            Reply::plain(502, "delivery not stored; retry\n")
        })?;
    Ok(Reply::plain(202, "stored\n"))
}

impl Intake {
    /// Appends `entry` to the intake queue. After a failure the next delivery
    /// connects and prepares the queue again, except when the queue refused the
    /// entry because it is full: then nothing is wrong with the connection, and
    /// whoever filled the queue gains no connection for each further request.
    fn store(&self, entry: Vec<u8>) -> Result<(), crate::transport::TransportError> {
        let known = self.queue().clone();
        let client = match known {
            Some(client) => client,
            None => {
                let global = Configuration::load_global(&self.home)?;
                let client = _queue::prepare(&EventTransport::from_config(&global)?)?;
                self.queue().insert(client).clone()
            }
        };
        _queue::store(&client, entry).map_err(|error| {
            if error.refusal() != Some(ErrorCode::STREAM_STORE_FAILED) {
                *self.queue() = None;
            }
            error.into()
        })
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Option<NatsClient>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
