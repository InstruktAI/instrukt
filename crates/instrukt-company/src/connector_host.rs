//! The connector host of `instrukt run` (`slack-connector`,
//! `teams-conversations`, and `conversations` specs): hosts and admits
//! declared company connectors (both outward-connection and push-route kinds),
//! manages their tasks and connection state, runs each outward-connection
//! connector's listen/reconnect loop publishing inbound messages directly to
//! `INSTRUKT_CONVERSATIONS`, and delegates per-connector supervision workers
//! (status, unavailable notices, private MCP sign-in DMs, permission rechecks,
//! and watermark reconnect read-back for connection kinds) to `_workers`. Each
//! connector is opened from the admitted generation current at each pass, its
//! secrets resolved from that generation: no connector reads a company's files.
mod _workers;

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::runtime::{Handle, Runtime};
use tokio::sync::mpsc::Sender as AsyncSender;
use tokio::sync::{Notify, oneshot, watch};
use tokio::task::JoinHandle;

use instrukt_connector::{
    ChannelNote, Clock, Connector, ConnectorError, Declared, Inbox, Incoming, Kind,
    PermissionCheck, SecretResolver,
};
use instrukt_core::config::{
    Admitted, AdmittedConversationRoute, AdmittedSecrets, COMPANY_AGENT_ROLE, Current, Env,
    connector_declaration,
};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::Wait;
use instrukt_runner::interfaces::{CompanyPorts, ConversationPublisher};
use instrukt_runner::state::RunnerState;
use jiff::Timestamp;
use serde_yaml_ng::Value;

use crate::conversations::{self, ConnectionState, EphemeralTracker, retain_incoming};

/// The target every log statement of the host carries: the module the host
/// and Slack shared before the cut, so the same settings select it.
const LOG_TARGET: &str = "instrukt_runner::connectors";

/// The pause between one connection's end and the next opening.
const RECONNECT: Duration = Duration::from_secs(1);

/// How long a whole loop (admission, the connection, read-back) waits after a
/// failure that carries no wait: a local failure or a defect. A fixed
/// supervision recheck, not a backoff.
const RECHECK: Duration = Duration::from_secs(60);

/// When a whole loop tries again after a failure: at the outside gate's
/// moment when the failure carried a wait, otherwise after [`RECHECK`].
fn after_failure(wait: Option<&Wait>, now: Instant) -> Instant {
    wait.map_or(now + RECHECK, Wait::until)
}

/// A host shutdown closes the watch or sets its value once.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|requested| *requested).await;
}

async fn sleep_until(until: Instant) {
    tokio::time::sleep_until(until.into()).await;
}

/// The connectors the host reaches: one company's, opened from a generation,
/// and the runner's clock.
pub trait Connectors: Send + Sync {
    /// The `key` connector of `company`, as `admitted` declares it and with
    /// the secrets it resolved.
    fn open(
        &self,
        admitted: &Admitted,
        company: &ProjectSlug,
        key: &str,
    ) -> Result<Box<dyn Connector>, ConnectorError>;
    fn ready(&self, _admitted: &Admitted, _company: &ProjectSlug, _key: &str) -> bool {
        true
    }
    fn set_ready(&self, _company: &ProjectSlug, _key: &str, _identity: Option<ConnectorIdentity>) {}

    /// The time now on the runner's clock.
    fn now(&self) -> Timestamp;
}

/// The kinds built into this process, each built once when the runner
/// starts, and the runner's clock.
#[derive(Clone, PartialEq)]
pub struct ConnectorIdentity {
    entry: Value,
    secrets: AdmittedSecrets,
    route: Option<AdmittedConversationRoute>,
    is_push: bool,
}

fn identity(admitted: &Admitted, company: &ProjectSlug, key: &str) -> Option<ConnectorIdentity> {
    let admitted_company = admitted.company(company)?;
    let declared = admitted_company
        .connectors
        .iter()
        .find(|connector| connector.key == key)?;
    let is_push =
        connector_declaration(&declared.kind).is_some_and(|decl| decl.transport.is_push());
    let route = if is_push {
        // Push connectors require a matching admitted conversation route to
        // become ready; a missing, removed, or withheld route withholds
        // readiness and stops stale supervision immediately.
        Some(admitted.conversation_route_for(company, key)?.clone())
    } else {
        None
    };
    Some(ConnectorIdentity {
        entry: declared.entry.clone(),
        secrets: admitted_company.secrets.clone(),
        route,
        is_push,
    })
}

type ConnectorKey = (ProjectSlug, String);

pub struct Directory {
    kinds: Vec<Box<dyn Kind>>,
    clock: Clock,
    ready: std::sync::Mutex<std::collections::HashMap<ConnectorKey, ConnectorIdentity>>,
}

impl Directory {
    pub fn new(kinds: Vec<Box<dyn Kind>>, clock: Clock) -> Self {
        Self {
            kinds,
            clock,
            ready: Default::default(),
        }
    }
}

impl Connectors for Directory {
    fn open(
        &self,
        admitted: &Admitted,
        company: &ProjectSlug,
        key: &str,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let not_admitted = || {
            ConnectorError::new(format!(
                "the {key} connector of company `{company}` is not admitted"
            ))
        };
        let admitted_company = admitted.company(company).ok_or_else(not_admitted)?;
        let declared = admitted_company
            .connectors
            .iter()
            .find(|declared| declared.key == key)
            .ok_or_else(not_admitted)?;
        let kind = self
            .kinds
            .iter()
            .find(|kind| kind.declaration().key == declared.kind)
            .ok_or_else(|| {
                ConnectorError::new(format!(
                    "this instrukt has no {} connector kind",
                    declared.kind
                ))
            })?;
        kind.open(
            company.as_str(),
            key,
            &declared_values(&declared.entry),
            &AdmittedResolver(&admitted_company.secrets),
        )
    }

    fn ready(&self, admitted: &Admitted, company: &ProjectSlug, key: &str) -> bool {
        let ready = self
            .ready
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ready
            .get(&(company.clone(), key.to_owned()))
            .is_some_and(|known| identity(admitted, company, key).as_ref() == Some(known))
    }

    fn set_ready(&self, company: &ProjectSlug, key: &str, identity: Option<ConnectorIdentity>) {
        let mut ready = self
            .ready
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (company.clone(), key.to_owned());
        if let Some(identity) = identity {
            ready.insert(key, identity);
        } else {
            ready.remove(&key);
        }
    }

    fn now(&self) -> Timestamp {
        (self.clock)()
    }
}

/// A declared entry's fields as values: text as text, whole numbers as
/// counts, and sequences of strings as identifier sets without flattening;
/// what a field means is its kind's declaration.
pub(crate) fn declared_values(entry: &Value) -> Declared {
    let mut declared = Declared::default();
    for (name, value) in entry.as_mapping().into_iter().flatten() {
        let Some(name) = name.as_str() else {
            continue;
        };
        if let Some(text) = value.as_str() {
            declared.insert_text(name, text);
        } else if let Some(count) = value.as_u64() {
            declared.insert_count(name, count);
        } else if let Some(seq) = value.as_sequence() {
            let items: Option<Vec<String>> = seq
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect();
            if let Some(items) = items {
                declared.insert_set(name, items);
            }
        }
    }
    declared
}

/// A company's secrets as its generation admitted them.
struct AdmittedResolver<'a>(&'a AdmittedSecrets);

impl SecretResolver for AdmittedResolver<'_> {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        self.0.resolve(reference).map(str::to_owned).ok_or_else(|| {
            ConnectorError::new(format!(
                "`{reference}` is not among the company's admitted secrets"
            ))
        })
    }
}

/// Close the exit channel before waking supervision, including on unwind.
struct ExitNotice {
    connection: Arc<Connection>,
    exited: Option<oneshot::Sender<()>>,
    wake: AsyncSender<()>,
}

impl Drop for ExitNotice {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let connection = &self.connection;
            connection
                .connectors
                .set_ready(&connection.company, &connection.key, None);
            connection.state(
                ConnectionState::Failed,
                Some("the connector's task stopped unexpectedly"),
            );
        }
        drop(self.exited.take());
        let _ = self.wake.try_send(());
    }
}

struct Hosted {
    company: ProjectSlug,
    key: String,
    task: JoinHandle<()>,
    exited: oneshot::Receiver<()>,
    identity: ConnectorIdentity,
    stop: watch::Sender<bool>,
    status_state: Arc<std::sync::Mutex<ConnectorStatusState>>,
}

#[derive(Debug)]
struct ConnectorStatusState {
    status: ConnectionState,
    runtime_failure: Option<String>,
    permission_finding: Option<String>,
}

impl Default for ConnectorStatusState {
    fn default() -> Self {
        Self {
            status: ConnectionState::Connecting,
            runtime_failure: None,
            permission_finding: None,
        }
    }
}

impl ConnectorStatusState {
    fn record_state(&mut self, status: ConnectionState, failure: Option<&str>) {
        self.status = status;
        self.runtime_failure = failure.map(str::to_owned);
        if status == ConnectionState::Stopped {
            self.permission_finding = None;
        }
    }

    fn record_permission_finding(&mut self, finding: Option<String>) {
        self.permission_finding = finding;
    }

    fn snapshot(&self) -> (ConnectionState, Option<String>) {
        (
            self.status,
            combine_failures(
                self.runtime_failure.as_deref(),
                self.permission_finding.as_deref(),
            ),
        )
    }
}

fn combine_failures(runtime: Option<&str>, permission: Option<&str>) -> Option<String> {
    match (runtime, permission) {
        (Some(runtime), Some(permission)) => Some(format!("{runtime}; {permission}")),
        (Some(runtime), None) => Some(runtime.to_owned()),
        (None, Some(permission)) => Some(permission.to_owned()),
        (None, None) => None,
    }
}

pub(super) enum AdmittedPermission {
    Ready,
    Degraded(Option<Wait>),
}

struct Connection {
    home: Home,
    current: Current,
    connectors: Arc<dyn Connectors>,
    ephemeral: Arc<EphemeralTracker>,
    publisher: Arc<dyn ConversationPublisher>,
    alert_ports: Option<Arc<dyn CompanyPorts>>,
    env: Env,
    company: ProjectSlug,
    key: String,
    status_state: Arc<std::sync::Mutex<ConnectorStatusState>>,
    supervise: AsyncSender<()>,
}

impl Connection {
    fn open(&self) -> Result<Box<dyn Connector>, ConnectorError> {
        self.connectors
            .open(&self.current.get(), &self.company, &self.key)
    }

    fn state(&self, status: ConnectionState, failure: Option<&str>) {
        self.status_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_state(status, failure);
        let _ = self.supervise.try_send(());
    }

    pub(super) fn set_permission_finding(&self, finding: Option<String>) {
        self.status_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_permission_finding(finding);
        let _ = self.supervise.try_send(());
    }
}

/// Parameters for starting hosted company connector supervision.
pub struct StartConnections<'a> {
    pub home: &'a Home,
    pub current: &'a Current,
    pub connectors: Arc<dyn Connectors>,
    pub ephemeral: Arc<EphemeralTracker>,
    pub publisher: Arc<dyn ConversationPublisher>,
    pub alert_ports: Option<Arc<dyn CompanyPorts>>,
    pub env: Env,
    pub supervise: AsyncSender<()>,
    pub meter: instrukt_outside::CallMeter,
}

/// The connections `instrukt run` holds open, supervised by the run loop.
pub struct Connections {
    runtime: &'static Runtime,
    home: Home,
    current: Current,
    connectors: Arc<dyn Connectors>,
    ephemeral: Arc<EphemeralTracker>,
    publisher: Arc<dyn ConversationPublisher>,
    alert_ports: Option<Arc<dyn CompanyPorts>>,
    env: Env,
    supervise: AsyncSender<()>,
    meter: instrukt_outside::CallMeter,
    hosted: Vec<Hosted>,
    published: Vec<instrukt_runner::runner::HostedConnector>,
}

impl Connections {
    /// Prepare hosted company connector supervision without opening outward
    /// connections yet; callers invoke [`Self::check`] once the conversation
    /// stream and durable consumer are prepared. `supervise` tells the run
    /// loop that a connection task ended.
    pub fn start(args: StartConnections<'_>) -> Result<Self, conversations::ConversationError> {
        let runtime = instrukt_outside::runtime::runtime()
            .map_err(|error| ConnectorError::new(error.to_string()))?;
        Ok(Self {
            runtime,
            home: args.home.clone(),
            current: args.current.clone(),
            connectors: args.connectors,
            ephemeral: args.ephemeral,
            publisher: args.publisher,
            alert_ports: args.alert_ports,
            env: args.env,
            supervise: args.supervise,
            meter: args.meter,
            hosted: Vec::new(),
            published: Vec::new(),
        })
    }

    fn spawn(&self, company: ProjectSlug, key: String, identity: ConnectorIdentity) -> Hosted {
        let status_state = Arc::new(std::sync::Mutex::new(ConnectorStatusState::default()));
        let connection = Arc::new(Connection {
            home: self.home.clone(),
            current: self.current.clone(),
            connectors: Arc::clone(&self.connectors),
            ephemeral: Arc::clone(&self.ephemeral),
            publisher: Arc::clone(&self.publisher),
            alert_ports: self.alert_ports.clone(),
            env: self.env.clone(),
            company: company.clone(),
            key: key.clone(),
            status_state: Arc::clone(&status_state),
            supervise: self.supervise.clone(),
        });
        let (stop, mut shutdown) = watch::channel(false);
        let (exit, exited) = oneshot::channel();
        let notice = ExitNotice {
            connection: Arc::clone(&connection),
            exited: Some(exit),
            wake: self.supervise.clone(),
        };
        let is_push = identity.is_push;
        let admitted_identity = identity.clone();
        let task = self.runtime.spawn(async move {
            let _notice = notice;
            let admitted = tokio::select! {
                biased;
                () = stopped(&mut shutdown) => None,
                permission = admit_connector(&connection) => Some(permission),
            };
            if let Some(permission) = admitted {
                let stopping = *shutdown.borrow();
                if !stopping {
                    connection.connectors.set_ready(
                        &connection.company,
                        &connection.key,
                        Some(admitted_identity),
                    );
                }
                let result =
                    _workers::supervise(Arc::clone(&connection), permission, is_push, shutdown)
                        .await;
                connection
                    .connectors
                    .set_ready(&connection.company, &connection.key, None);
                match result {
                    Ok(()) => connection.state(ConnectionState::Stopped, None),
                    Err(error) => connection.state(ConnectionState::Failed, Some(&error)),
                }
            } else {
                connection
                    .connectors
                    .set_ready(&connection.company, &connection.key, None);
            }
        });
        Hosted {
            company,
            key,
            task,
            exited,
            identity,
            stop,
            status_state,
        }
    }

    /// Reconcile hosted connections with the admitted generation.
    pub fn check(&mut self) {
        let admitted = self.current.get();
        let demand = conversations::admitted_demand(&admitted);
        for hosted in &self.hosted {
            if identity(&admitted, &hosted.company, &hosted.key).as_ref() != Some(&hosted.identity)
            {
                hosted.stop.send_replace(true);
                self.connectors
                    .set_ready(&hosted.company, &hosted.key, None);
            }
        }
        self.hosted.retain_mut(|hosted| {
            if matches!(
                hosted.exited.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ) {
                return true;
            }
            self.connectors
                .set_ready(&hosted.company, &hosted.key, None);
            false
        });
        for (company, key) in demand {
            if self
                .hosted
                .iter()
                .any(|hosted| hosted.company == company && hosted.key == key)
            {
                continue;
            }
            let Some(identity) = identity(&admitted, &company, &key) else {
                continue;
            };
            self.hosted.push(self.spawn(company, key, identity));
        }
        let mut hosted: Vec<instrukt_runner::runner::HostedConnector> = self
            .hosted
            .iter()
            .filter(|hosted| !*hosted.stop.borrow())
            .map(|hosted| {
                let (state, failure) = hosted
                    .status_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .snapshot();
                instrukt_runner::runner::HostedConnector {
                    company: hosted.company.to_string(),
                    connector: hosted.key.clone(),
                    state: state.as_str().to_owned(),
                    failure,
                }
            })
            .collect();
        hosted.sort_by(|a, b| (&a.company, &a.connector).cmp(&(&b.company, &b.connector)));
        if hosted != self.published {
            match instrukt_runner::runner::publish_hosted(&self.home, &hosted) {
                Ok(()) => self.published = hosted,
                Err(error) => {
                    tracing::warn!(target: LOG_TARGET, event = "connector_hosting_unpublished", %error)
                }
            }
        }
        self.flush_meter();
    }

    fn flush_meter(&self) {
        if !self.meter.is_empty() {
            let snapshot = self.meter.drain();
            instrukt_runner::outside_calls::record_handover(
                &self.home,
                snapshot,
                self.connectors.now(),
            );
        }
    }
}

async fn admit_connector(connection: &Connection) -> AdmittedPermission {
    loop {
        let result = match connection.open() {
            Ok(connector) => connector.check_permissions().await,
            Err(error) => Err(error),
        };
        let error = match result {
            Ok(PermissionCheck::Ready) => {
                connection.set_permission_finding(None);
                return AdmittedPermission::Ready;
            }
            Ok(PermissionCheck::Degraded { finding, wait }) => {
                connection.set_permission_finding(Some(finding));
                return AdmittedPermission::Degraded(wait);
            }
            Err(error) => error,
        };
        connection.state(ConnectionState::Failed, Some(&error.to_string()));
        sleep_until(after_failure(error.wait.as_ref(), Instant::now())).await;
    }
}

impl Drop for Connections {
    fn drop(&mut self) {
        for hosted in &self.hosted {
            hosted.stop.send_replace(true);
            self.connectors
                .set_ready(&hosted.company, &hosted.key, None);
        }
        let hosted = std::mem::take(&mut self.hosted);
        if hosted.is_empty() {
            return;
        }
        let finish = async move {
            for hosted in hosted {
                if let Err(error) = hosted.task.await {
                    tracing::error!(target: LOG_TARGET, event = "connector_task_failed", %error);
                }
            }
        };
        match Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| self.runtime.block_on(finish));
            }
            Ok(_) => {
                self.runtime.spawn(finish);
            }
            Err(_) => {
                self.runtime.block_on(finish);
            }
        }
        self.flush_meter();
        if !self.published.is_empty() {
            let _ = instrukt_runner::runner::publish_hosted(&self.home, &[]);
            self.published.clear();
        }
    }
}

/// Thin protocol adapter inbox: publishes each addressed `Incoming` message
/// onto `INSTRUKT_CONVERSATIONS` with deterministic `Nats-Msg-Id` before
/// returning `Ok(())` so Socket Mode acknowledges only after JetStream
/// persists the message.
struct HostInbox {
    connection: Arc<Connection>,
    read_back: Arc<Notify>,
}

impl Inbox for HostInbox {
    fn retain(&self, incoming: Incoming) -> Result<(), ConnectorError> {
        let Connection {
            company, publisher, ..
        } = self.connection.as_ref();
        retain_incoming(publisher.as_ref(), company, incoming)
    }

    fn retain_pending(&self, incoming: Incoming) -> Result<(), ConnectorError> {
        let now = self.connection.connectors.now();
        let answer_from = now - conversations::read_back::ANSWERING_BOUND;
        if incoming.written_at < answer_from {
            let Connection {
                home,
                current,
                env,
                alert_ports,
                company,
                key,
                ..
            } = self.connection.as_ref();
            let reference = format!("{company}:{key}:{}", incoming.conversation);
            let config = current.get().global().clone();
            let detail = format!(
                "missed pending message {} written at {} (older than answering bound)",
                incoming.message, incoming.written_at
            );
            conversations::read_back::blocking(|| {
                instrukt_runner::anomaly::notify(
                    home,
                    &config,
                    env,
                    alert_ports.as_deref(),
                    &reference,
                    Some(detail.as_str()),
                    now,
                )
            });
            return Ok(());
        }
        self.retain(incoming)
    }

    fn member_joined(&self, member: &str) -> Result<(), ConnectorError> {
        let Connection {
            home,
            current,
            connectors,
            company,
            key,
            ..
        } = self.connection.as_ref();
        let admitted = current.get();
        let declared = admitted
            .company(company)
            .and_then(|admitted| admitted.connectors.iter().find(|entry| &entry.key == key))
            .ok_or_else(|| {
                ConnectorError::new(format!(
                    "company {company} declares no connector `{key}` that serves"
                ))
            })?;
        // A further connector for another role reports the same person: only
        // the company agent's own connector has them met.
        if declared.role.as_str() != COMPANY_AGENT_ROLE {
            return Ok(());
        }
        conversations::record_member_joined(home, company, key, member, connectors.now())
            .map_err(|error| ConnectorError::new(error.to_string()))
    }

    fn channel_changed(&self, note: ChannelNote) -> Result<(), ConnectorError> {
        let Connection {
            home,
            connectors,
            company,
            key,
            ..
        } = self.connection.as_ref();
        conversations::note_channel_change(
            &RunnerState::new(home),
            company,
            key,
            &note,
            connectors.now(),
        )
        .map_err(|error| ConnectorError::new(error.to_string()))
    }

    fn connected(&self) {
        self.read_back.notify_one();
        self.connection.state(ConnectionState::Connected, None);
    }

    fn unretained(&self, cause: &str) {
        self.connection
            .state(ConnectionState::Connected, Some(cause));
    }
}

/// Keep one company's connection open until `stop`: a refused or dropped
/// connection is recorded and retried.
async fn listen(
    connection: &Arc<Connection>,
    mut shutdown: watch::Receiver<bool>,
    read_back: Arc<Notify>,
) {
    while !*shutdown.borrow() {
        connection.state(ConnectionState::Connecting, None);
        let inbox: Arc<dyn Inbox> = Arc::new(HostInbox {
            connection: Arc::clone(connection),
            read_back: Arc::clone(&read_back),
        });
        let result = match connection.open() {
            Ok(connector) => connector.listen(inbox, shutdown.clone()).await,
            Err(error) => Err(error),
        };
        if *shutdown.borrow() {
            break;
        }
        let until = match result {
            Ok(()) => Instant::now() + RECONNECT,
            Err(error) => {
                if error.wait.is_none() {
                    tracing::warn!(target: LOG_TARGET, event = "connector_failed", company = %connection.company, connector = %connection.key, error = %error);
                }
                connection.state(ConnectionState::Failed, Some(&error.to_string()));
                after_failure(error.wait.as_ref(), Instant::now())
            }
        };
        tokio::select! {
            () = stopped(&mut shutdown) => break,
            () = sleep_until(until) => {}
        }
    }
}

/// A wait the outside gate gives `after` past `base` on its monotonic source.
#[cfg(test)]
fn wait_after(base: Instant, after: Duration) -> Wait {
    let gate = instrukt_outside::Gate::new(
        Arc::new(|| "2026-11-20T10:00:00Z".parse().unwrap()),
        Arc::new(move || base),
        instrukt_outside::Report::to(|_| {}),
    );
    let settings = instrukt_outside::Settings {
        backoff: instrukt_outside::Backoff::new(after, after).unwrap(),
        ..Default::default()
    };
    let key = instrukt_outside::Key::new("test", ["acme"]).item("method");
    let unavailable = instrukt_outside::Unavailable {
        reason: instrukt_outside::Reason::Unreachable,
        extent: instrukt_outside::Extent::Key,
        named: None,
    };
    match gate.attempt(&key, &settings, || {
        instrukt_outside::Tried::<(), ()>::Unavailable(unavailable, ())
    }) {
        instrukt_outside::Attempted::Wait { wait, .. } => wait,
        _ => panic!("a wait"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_loop_retries_at_the_wait_or_after_the_recheck() {
        let now = Instant::now();
        let wait = wait_after(now, Duration::from_secs(7));
        assert_eq!(after_failure(Some(&wait), now), wait.until());
        assert_eq!(after_failure(None, now), now + RECHECK);
    }

    #[test]
    fn a_declared_entry_reaches_its_kind_as_text_counts_and_sets() {
        let entry: Value = serde_yaml_ng::from_str(
            "{app_token: '${A}', context_messages: 5, admin_group_ids: ['grp-1', 'grp-2']}",
        )
        .unwrap();
        let declared = declared_values(&entry);
        assert_eq!(declared.text("app_token"), Some("${A}"));
        assert_eq!(declared.count("context_messages"), Some(5));
        assert_eq!(
            declared.set("admin_group_ids"),
            Some(&["grp-1".to_owned(), "grp-2".to_owned()][..])
        );
        // Sets are never flattened into text.
        assert_eq!(declared.text("admin_group_ids"), None);
    }

    #[test]
    fn status_state_preserves_permission_finding_until_cleared_or_stopped() {
        let mut status = ConnectorStatusState::default();
        status.record_permission_finding(Some("degraded".into()));
        assert_eq!(
            status.snapshot(),
            (ConnectionState::Connecting, Some("degraded".into()))
        );
        status.record_state(ConnectionState::Connecting, None);
        assert_eq!(
            status.snapshot(),
            (ConnectionState::Connecting, Some("degraded".into()))
        );
        status.record_state(ConnectionState::Connected, None);
        assert_eq!(
            status.snapshot(),
            (ConnectionState::Connected, Some("degraded".into()))
        );
        status.record_permission_finding(None);
        assert_eq!(status.snapshot(), (ConnectionState::Connected, None));
        status.record_permission_finding(Some("degraded".into()));
        assert_eq!(
            status.snapshot(),
            (ConnectionState::Connected, Some("degraded".into()))
        );
        status.record_state(ConnectionState::Stopped, None);
        assert_eq!(status.snapshot(), (ConnectionState::Stopped, None));
        status.record_state(ConnectionState::Connecting, None);
        assert_eq!(status.snapshot(), (ConnectionState::Connecting, None));
    }

    #[test]
    fn start_defers_opening_connectors_until_check_is_called() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Condvar, Mutex};

        use instrukt_core::config::{
            COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION, NativeCapabilities,
            RuntimeDeclaration, install_runtime_declarations,
        };

        static RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
            name: "t3",
            purges_threads: true,
            worktree_create: true,
            worktree_attach: true,
            cold_text_source: true,
            link: false,
            notify: false,
            unattended_agent_selection: true,
            native_capabilities: NativeCapabilities {
                shared_delegation: true,
                worktree_attach: true,
                agent_selection: true,
            },
            turn_files: None,
            shipped_yaml: "",
            legacy_history_normalizer: None,
        };
        static RUNTIMES: [&RuntimeDeclaration; 1] = [&RUNTIME];

        struct RecordingConnectors {
            opened: Arc<AtomicUsize>,
            signal: Arc<(Mutex<usize>, Condvar)>,
        }

        impl Connectors for RecordingConnectors {
            fn open(
                &self,
                _admitted: &Admitted,
                _company: &ProjectSlug,
                _key: &str,
            ) -> Result<Box<dyn Connector>, ConnectorError> {
                let count = self.opened.fetch_add(1, Ordering::AcqRel) + 1;
                let (lock, cvar) = &*self.signal;
                *lock.lock().unwrap() = count;
                cvar.notify_all();
                Err(ConnectorError::new("stub connector stops after recording"))
            }

            fn now(&self) -> Timestamp {
                "2030-01-01T00:00:00Z".parse().unwrap()
            }
        }

        struct NoopPublisher;

        impl ConversationPublisher for NoopPublisher {
            fn publish(&self, _msg_id: &str, _payload: Vec<u8>) -> Result<(), String> {
                Ok(())
            }
        }

        install_runtime_declarations(&RUNTIMES);
        crate::install_test_connectors();

        let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(root.path().to_path_buf());
        let acme = ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&acme);
        instrukt_core::fsx::create_dir_all(home.state_dir()).unwrap();
        instrukt_core::fsx::create_dir_all(&company_dir).unwrap();
        instrukt_core::fsx::write(
            home.global_config(),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n"
            ),
        )
        .unwrap();
        instrukt_core::fsx::write(
            company_dir.join(COMPANY_DOCUMENT),
            format!(
                "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nconnectors:\n  slack:\n    kind: slack\n    handle: '@acme'\n"
            ),
        )
        .unwrap();
        instrukt_test_support::repo::git(
            &company_dir,
            ["init", "--quiet", "--initial-branch=main"],
        )
        .unwrap();
        instrukt_test_support::repo::git(&company_dir, ["add", COMPANY_DOCUMENT]).unwrap();
        instrukt_test_support::repo::git(&company_dir, ["commit", "--quiet", "-m", "init company"])
            .unwrap();
        instrukt_core::fsx::write(
            home.index_file(),
            "schema_version: 4\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n",
        )
        .unwrap();

        let candidate = Admitted::load(&home).unwrap();
        assert!(candidate.complete, "{:?}", candidate.findings);
        let current = Current::new(candidate.generation);
        let opened = Arc::new(AtomicUsize::new(0));
        let signal = Arc::new((Mutex::new(0usize), Condvar::new()));
        let (supervise, _supervision) = tokio::sync::mpsc::channel(4);

        let mut connections = Connections::start(StartConnections {
            home: &home,
            current: &current,
            connectors: Arc::new(RecordingConnectors {
                opened: Arc::clone(&opened),
                signal: Arc::clone(&signal),
            }),
            ephemeral: Arc::new(EphemeralTracker::new()),
            publisher: Arc::new(NoopPublisher),
            alert_ports: None,
            env: Env::default(),
            supervise,
            meter: instrukt_outside::CallMeter::new(),
        })
        .unwrap();

        assert!(
            !home.runner_hosts_file().exists(),
            "Connections::start must not publish hosted connectors before check() runs"
        );
        assert_eq!(
            opened.load(Ordering::Acquire),
            0,
            "Connections::start must not open any connector before check() runs"
        );

        connections.check();
        assert!(
            home.runner_hosts_file().exists(),
            "Connections::check must publish hosted connectors once admitted"
        );
        let (lock, cvar) = &*signal;
        let guard = lock.lock().unwrap();
        let (guard, _) = cvar
            .wait_timeout_while(guard, Duration::from_secs(5), |count| *count == 0)
            .unwrap();
        assert!(
            *guard >= 1,
            "Connections::check must invoke Connectors::open for admitted demand"
        );
        drop(guard);
        drop(connections);
    }
}
