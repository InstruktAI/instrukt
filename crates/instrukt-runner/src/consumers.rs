//! Independent retained reactions over the event streams
//! (`project/instrukt/spec/feature/runner/event-consumers`). The stream owns
//! delivery bookkeeping: each reader's position, attempts, redelivery and
//! repeat dropping. A reaction is acknowledged after it succeeds.

mod _activation;
mod _agents_reconfigured;
mod _change_notices;
mod _conversation_host;
mod _keyed;
mod _operator_alert;
mod _parking;
mod _reader;
mod _review_delivery;
mod _website_chat_reply;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde_json::Value;

use crate::events::{EventEnvelope, HomeKind, ReferenceKind, TypePattern};
use crate::state::RunnerState;
use crate::transport::{EventScope, EventTransport, TransportError};

pub(crate) use _activation::consumer as activation_consumer;
pub(crate) use _activation::{
    ACTIVATION_CONSUMER, REPLACEABLE, company_configured_declaration, end_replaceable,
    subscriptions,
};
pub(crate) use _agents_reconfigured::consumer as agents_reconfigured_consumer;
pub(crate) use _change_notices::{
    ChangeNoticeBox, ProjectNotices, consumer as change_notices_consumer,
};
pub(crate) use _conversation_host::{ConversationConsumerHost, LiveConversationPublisher};
pub use _keyed::{
    CONVERSATION_MAX_ACK_PENDING, CONVERSATION_MAX_DELIVER, DeliveryMode, KeyedConsumerConfig,
    KeyedConsumerRuntime, KeyedDelivery, KeyedHandler, KeyedOutcome, KeyedWorkers,
    prepare_keyed_consumer,
};
pub(crate) use _operator_alert::{OperatorAlertDelivery, consumer as operator_alert_consumer};
pub(crate) use _review_delivery::consumer as review_delivery_consumer;
pub(crate) use _website_chat_reply::consumer as website_chat_reply_consumer;

/// The runner's retained consumers, shared by `instrukt run`/`tick`,
/// `instrukt install`, and `instrukt events status`.
///
/// `include_hosted_connectors` is `true` for long-lived `instrukt run`,
/// `instrukt install`, and `instrukt events status`, and `false` for one-shot
/// `instrukt tick` so `tick` never steals `company.website_chat.reply_posted`
/// deliveries from a live `instrukt run` process holding the SSE hub.
pub(crate) fn runner_consumers(
    home: &instrukt_core::home::Home,
    state: &RunnerState,
    wakeup: tokio::sync::mpsc::Sender<()>,
    work: Option<Arc<dyn crate::interfaces::SessionBindings>>,
    alert_delivery: Option<OperatorAlertDelivery>,
    notices: ChangeNoticeBox,
    include_hosted_connectors: bool,
) -> Result<Vec<Consumer>, crate::events::TypePatternError> {
    let company = alert_delivery.as_ref().and_then(|d| d.company.clone());
    let mut list = vec![
        activation_consumer(home, state, wakeup.clone())?,
        review_delivery_consumer(state, wakeup.clone())?,
        agents_reconfigured_consumer(home, state, wakeup.clone(), work, company.clone())?,
        operator_alert_consumer(home, alert_delivery)?,
        change_notices_consumer(home, notices, wakeup)?,
    ];
    if include_hosted_connectors {
        list.push(website_chat_reply_consumer(home, company)?);
    }
    Ok(list)
}

/// Has the run loop deliver what a reaction retained. A retained entry waits
/// for the next invocation when no run loop is left to hear it.
fn signal_wakeup(wakeup: &tokio::sync::mpsc::Sender<()>, consumer: &str) {
    if let Err(tokio::sync::mpsc::error::TrySendError::Closed(())) = wakeup.try_send(()) {
        tracing::debug!(
            event = "consumer_wakeup_unheard",
            consumer,
            "retained inputs remain durable for the next invocation"
        );
    }
}

pub const MAX_HANDLING_ATTEMPTS: u32 = 3;
/// How long an attempt may run without an outcome before its message is
/// offered again.
pub const STALE_PENDING: Duration = Duration::from_millis(30_000);
pub const RECOVERY_SWEEP: Duration = Duration::from_millis(5_000);
pub const TICK_ENTRY_BUDGET: usize = 50;
/// How long a source transition waits for the readers it replaces.
const HANDOVER_WAIT: Duration = Duration::from_secs(1);

/// Selection reads envelope attributes only. Empty kind lists impose no kind filter.
#[derive(Debug, Clone)]
pub struct Interest {
    pub patterns: Vec<TypePattern>,
    /// For an event that is not an external fact: only one this computer
    /// emitted.
    pub own_computer_only: bool,
    /// An external fact, recognised by its inbound-source subject, is
    /// selected only on the computer that reacts to external facts.
    pub external_on_reacting: bool,
    pub subject_kinds: Vec<ReferenceKind>,
    pub home_kinds: Vec<HomeKind>,
}

impl Interest {
    /// Whether `event` is selected on `computer`, where `reacting` is the
    /// computer that reacts to external facts, if any.
    pub fn matches(&self, event: &EventEnvelope, computer: &str, reacting: Option<&str>) -> bool {
        let reach = if self.external_on_reacting && is_external(event) {
            reacting == Some(computer)
        } else {
            !self.own_computer_only || event.source == computer
        };
        reach
            && self
                .patterns
                .iter()
                .any(|pattern| pattern.matches(&event.event_type))
            && (self.subject_kinds.is_empty()
                || self
                    .subject_kinds
                    .iter()
                    .any(|kind| kind.as_str() == event.subject.kind()))
            && (self.home_kinds.is_empty()
                || event
                    .home
                    .kind()
                    .is_some_and(|kind| self.home_kinds.contains(&kind)))
    }
}

/// Whether `event` is an external fact: one published from a verified webhook
/// delivery, recognised by its inbound-source subject.
pub fn is_external(event: &EventEnvelope) -> bool {
    event.subject.kind() == crate::events::ReferenceKind::InboundSource.as_str()
}

/// The reaction owns idempotent acceptance at its effect boundary: a message
/// can be offered again after its effect was accepted.
pub type Reaction = dyn Fn(&EventEnvelope, Timestamp) -> Result<Value, ReactionError> + Send + Sync;

#[derive(Debug, thiserror::Error)]
#[error("{stage}: {detail}")]
pub struct ReactionError {
    pub stage: String,
    pub detail: String,
}

#[derive(Clone)]
pub struct Consumer {
    pub name: String,
    pub interest: Interest,
    pub scopes: Vec<EventScope>,
    pub reaction: Arc<Reaction>,
}

impl std::fmt::Debug for Consumer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Consumer")
            .field("name", &self.name)
            .field("interest", &self.interest)
            .field("scopes", &self.scopes)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConsumerError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    State(#[from] crate::state::StateError),
    #[error("retained consumer names must be nonempty and unique: `{0}`")]
    Name(String),
    #[error("cannot start retained consumer reader: {0}")]
    Thread(#[from] std::io::Error),
    #[error("cannot read which computer reacts to external facts: {0}")]
    Reacting(#[from] instrukt_core::config::ConfigError),
}

/// One registration set for a runner invocation. Every stream a consumer
/// selects has its own reader; a single reaction gate serializes each
/// logical consumer across its streams.
#[derive(Clone)]
pub struct ConsumerRuntime {
    state: RunnerState,
    transport: Arc<EventTransport>,
    computer: String,
    consumers: Vec<Consumer>,
    gates: Vec<Arc<Mutex<()>>>,
}

impl ConsumerRuntime {
    pub fn new(
        state: RunnerState,
        transport: Arc<EventTransport>,
        computer: &str,
        consumers: Vec<Consumer>,
    ) -> Result<Self, ConsumerError> {
        let mut names = HashSet::new();
        for consumer in &consumers {
            if consumer.name.trim().is_empty() || !names.insert(&consumer.name) {
                return Err(ConsumerError::Name(consumer.name.clone()));
            }
        }
        let gates = consumers.iter().map(|_| Arc::new(Mutex::new(()))).collect();
        Ok(Self {
            state,
            transport,
            computer: computer.into(),
            consumers,
            gates,
        })
    }

    /// Each consumer with each stream it selects.
    fn readers(&self) -> impl Iterator<Item = (&Consumer, &Arc<Mutex<()>>, EventScope)> {
        self.consumers
            .iter()
            .zip(&self.gates)
            .flat_map(|(consumer, gate)| {
                consumer
                    .scopes
                    .iter()
                    .map(move |scope| (consumer, gate, *scope))
            })
    }

    /// Prepare the readers of `scope`'s stream, returning deduplicated concrete
    /// failure causes for callers that surface them in installation findings.
    fn prepare_scope_failures(&self, scope: EventScope) -> Vec<String> {
        let mut failures = Vec::new();
        for (consumer, gate, selected) in self.readers() {
            if selected != scope {
                continue;
            }
            if let Err(error) = _reader::Reader::new(self, consumer, gate, scope).prepare() {
                tracing::warn!(event = "consumer_prepare_failed", consumer = %consumer.name, scope = scope.as_str(), error = %error);
                let detail = format!("the {} messaging endpoint: {error}", scope.as_str());
                if !failures.contains(&detail) {
                    failures.push(detail);
                }
            }
        }
        failures
    }

    /// Prepare the readers of `scope`'s stream, before this invocation's
    /// local producers run.
    pub fn prepare_scope(&self, scope: EventScope) -> bool {
        self.prepare_scope_failures(scope).is_empty()
    }

    /// One bounded pending-first opportunity for every independent reader.
    pub fn drain(&self, now: Timestamp) {
        std::thread::scope(|threads| {
            for (consumer, gate, scope) in self.readers() {
                threads.spawn(move || {
                    let reader = _reader::Reader::new(self, consumer, gate, scope);
                    if let Err(error) = reader.drain(now, TICK_ENTRY_BUDGET, None) {
                        tracing::warn!(event = "consumer_drain_failed", consumer = %consumer.name, scope = scope.as_str(), error = %error);
                    }
                });
            }
        });
    }

    /// One bounded pending-first opportunity for every reader of `target_scope`.
    pub fn drain_scope(&self, target_scope: EventScope, now: Timestamp) {
        std::thread::scope(|threads| {
            for (consumer, gate, scope) in self.readers() {
                if scope != target_scope {
                    continue;
                }
                threads.spawn(move || {
                    let reader = _reader::Reader::new(self, consumer, gate, scope);
                    if let Err(error) = reader.drain(now, TICK_ENTRY_BUDGET, None) {
                        tracing::warn!(event = "consumer_drain_failed", consumer = %consumer.name, scope = scope.as_str(), error = %error);
                    }
                });
            }
        });
    }

    /// Hosted by instrukt run, independent of its source-acquisition wake-ups.
    pub fn start(
        &self,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Result<ConsumerWorkers, ConsumerError> {
        let stop = Arc::new(Stop {
            requested: AtomicBool::new(false),
            mutex: Mutex::new(()),
            wake: Condvar::new(),
        });
        let mut workers = ConsumerWorkers {
            stop,
            threads: Vec::new(),
        };
        for (consumer, gate, scope) in self.readers() {
            let runtime = self.clone();
            let consumer = consumer.clone();
            let gate = Arc::clone(gate);
            let clock = Arc::clone(&clock);
            let name = format!("event-{}-{}", consumer.name, scope.as_str());
            workers.host(name, move || {
                let reader = _reader::Reader::new(&runtime, &consumer, &gate, scope);
                // A reader with nothing to read waits on its stream for up to
                // the sweep instead of sleeping.
                match reader.drain(clock(), TICK_ENTRY_BUDGET, Some(RECOVERY_SWEEP)) {
                    Ok(_reader::DrainState::BudgetUsed | _reader::DrainState::Waited) => true,
                    Ok(_reader::DrainState::Waiting) => false,
                    Err(error) => {
                        tracing::warn!(event = "consumer_reader_failed", consumer = %consumer.name, scope = scope.as_str(), error = %error);
                        false
                    }
                }
            })?;
        }
        Ok(workers)
    }
}

struct Stop {
    requested: AtomicBool,
    mutex: Mutex<()>,
    wake: Condvar,
}

/// Dropping the host requests shutdown and joins its readers. In-flight reaction
/// acceptance may finish; unresolved stream entries remain pending on interruption.
pub struct ConsumerWorkers {
    stop: Arc<Stop>,
    threads: Vec<JoinHandle<()>>,
}

impl ConsumerWorkers {
    /// Runs `step` again and again in a thread `name`, until these workers
    /// stop: at once after a step that returned `true`, else after the sweep.
    pub(crate) fn host(
        &mut self,
        name: String,
        step: impl Fn() -> bool + Send + 'static,
    ) -> std::io::Result<()> {
        let stop = Arc::clone(&self.stop);
        let thread = std::thread::Builder::new().name(name).spawn(move || {
            while !stop.requested.load(Ordering::Acquire) {
                if step() {
                    continue;
                }
                let guard = stop
                    .mutex
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let _wait = stop.wake.wait_timeout_while(guard, RECOVERY_SWEEP, |_| {
                    !stop.requested.load(Ordering::Acquire)
                });
            }
        })?;
        self.threads.push(thread);
        Ok(())
    }

    fn request_stop(&self) {
        let _guard = self
            .stop
            .mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.stop.requested.store(true, Ordering::Release);
        self.stop.wake.notify_all();
    }

    /// Signal once and wait only through the same deadline as source binding.
    /// The caller keeps ownership of unfinished threads for the next wake.
    pub(crate) fn stop_for_handover(&self) -> bool {
        self.request_stop();
        let deadline = Instant::now() + HANDOVER_WAIT;
        loop {
            if self.threads.iter().all(JoinHandle::is_finished) {
                return true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            std::thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    }
}

impl Drop for ConsumerWorkers {
    fn drop(&mut self) {
        self.request_stop();
        for thread in self.threads.drain(..) {
            if thread.join().is_err() {
                tracing::error!(event = "consumer_reader_panicked");
            }
        }
    }
}

pub(crate) const RUNNER_TRANSITION: &str = "consumer-source-transition:runner";

/// What `instrukt events status` shows of the retained consumers: the
/// published subscriptions the activation matcher drops, each named with
/// why, or why the index cannot be read.
pub(crate) fn status(home: &instrukt_core::home::Home) -> Value {
    match _activation::subscriptions(home) {
        Ok(subscriptions) => {
            serde_json::json!({"subscriptions": {"dropped": subscriptions.dropped}})
        }
        Err(error) => serde_json::json!({"subscriptions": {"error": error.to_string()}}),
    }
}

/// The runtime of the runner's retained consumers on `home`'s endpoints, as
/// `computer`.
fn activation_runtime(
    home: &instrukt_core::home::Home,
    config: &instrukt_core::config::Configuration,
    computer: &instrukt_core::machine::MachineId,
) -> anyhow::Result<ConsumerRuntime> {
    let state = RunnerState::new(home);
    let (wakeup, _) = tokio::sync::mpsc::channel(1);
    Ok(ConsumerRuntime::new(
        state.clone(),
        Arc::new(EventTransport::from_config(config)?),
        computer.as_str(),
        runner_consumers(
            home,
            &state,
            wakeup,
            None,
            None,
            ChangeNoticeBox::default(),
            true,
        )?,
    )?)
}

/// Prepare the requested runner readers before installation admits producers,
/// as ordinary runner startup prepares them. `events` prepares event readers on
/// both endpoints; `conversations` prepares `INSTRUKT_CONVERSATIONS` and the
/// local `company-conversations` keyed consumer without touching domain event
/// streams or the cluster endpoint.
pub(crate) fn prepare_installation(
    home: &instrukt_core::home::Home,
    events: bool,
    conversations: bool,
) -> anyhow::Result<()> {
    if !events && !conversations {
        return Ok(());
    }
    let config = instrukt_core::config::Configuration::load_global(home)?;
    let computer = instrukt_core::machine::machine_id(home)?;
    let mut failures = Vec::new();
    if events {
        let runtime = activation_runtime(home, &config, &computer)?;
        failures.extend(runtime.prepare_scope_failures(EventScope::Local));
        failures.extend(runtime.prepare_scope_failures(EventScope::Cluster));
        if let Err(error) = crate::webhooks::install_intake(&config, &computer) {
            failures.push(format!("the webhook intake queue: {error}"));
        }
    }
    if conversations {
        let transport = EventTransport::from_config(&config)?;
        if let Err(error) = _keyed::prepare_keyed_consumer(
            &transport,
            &KeyedConsumerConfig::conversations(),
            computer.as_str(),
        ) {
            tracing::warn!(
                event = "consumer_prepare_failed",
                consumer = crate::transport::CONVERSATIONS_CONSUMER,
                scope = EventScope::Local.as_str(),
                %error
            );
            let detail = format!(
                "the {} messaging endpoint: {error}",
                EventScope::Local.as_str()
            );
            if !failures.contains(&detail) {
                failures.push(detail);
            }
        }
    }
    anyhow::ensure!(
        failures.is_empty(),
        "retained reader preparation failed ({}); restore the messaging endpoints and rerun instrukt install",
        failures.join("; ")
    );
    Ok(())
}

enum ScopeInspection {
    Reachable {
        client: Box<crate::transport::NatsClient>,
        dead_letters: Option<u64>,
    },
    Unreachable,
}

fn scope_slot(scope: EventScope) -> usize {
    match scope {
        EventScope::Local => 0,
        EventScope::Cluster => 1,
    }
}

fn inspect_streams_on(
    transport: &EventTransport,
    scope: EventScope,
    streams: &[&str],
    findings: &mut Vec<String>,
) -> ScopeInspection {
    let client = match transport.endpoint(scope) {
        Ok(client) => client,
        Err(error) => {
            findings.push(format!(
                "the {} messaging endpoint: {error}",
                scope.as_str()
            ));
            return ScopeInspection::Unreachable;
        }
    };
    let mut dead_letters = None;
    for &stream in streams {
        match client.stream_info(stream) {
            Ok(Some(info)) if stream == scope.dead_letters() => {
                dead_letters = Some(info.state.messages);
            }
            Ok(Some(_)) => {}
            Ok(None) => findings.push(format!(
                "the {} endpoint lacks the stream {stream}; run instrukt install",
                scope.as_str()
            )),
            Err(error) => {
                findings.push(format!(
                    "the {} messaging endpoint: {}",
                    scope.as_str(),
                    TransportError::from(error)
                ));
                return ScopeInspection::Unreachable;
            }
        }
    }
    ScopeInspection::Reachable {
        client: Box::new(client),
        dead_letters,
    }
}

/// Each requested runner reader as its endpoint shows it: consumer identity,
/// reachability, its stream and reader, the messages it has in flight and not
/// yet read, and the dead letters kept for its stream. Shared endpoint and
/// stream checks are reported once per scope; each missing reader is reported
/// beside the readings. Reading creates no machine identity.
pub(crate) fn inspect(
    home: &instrukt_core::home::Home,
    config: &instrukt_core::config::Configuration,
    events: bool,
    conversations: bool,
) -> anyhow::Result<(Vec<Value>, Vec<String>)> {
    if !events && !conversations {
        return Ok((Vec::new(), Vec::new()));
    }
    let computer = instrukt_core::machine::existing_machine_id(home)?.ok_or_else(|| {
        anyhow::anyhow!("machine identity missing; run instrukt install before reader inspection")
    })?;
    let mut scopes: [Option<ScopeInspection>; 2] = [None, None];
    let mut readings = Vec::new();
    let mut findings = Vec::new();
    let transport = Arc::new(EventTransport::from_config(config)?);
    if events {
        let state = RunnerState::new(home);
        let (wakeup, _) = tokio::sync::mpsc::channel(1);
        let runtime = ConsumerRuntime::new(
            state.clone(),
            Arc::clone(&transport),
            computer.as_str(),
            runner_consumers(
                home,
                &state,
                wakeup,
                None,
                None,
                ChangeNoticeBox::default(),
                true,
            )?,
        )?;
        for (consumer, gate, scope) in runtime.readers() {
            let slot = scope_slot(scope);
            let inspected = scopes[slot].get_or_insert_with(|| {
                let streams = [
                    scope.stream(),
                    scope.dead_letters(),
                    crate::transport::ADVISORY_STREAM,
                ];
                inspect_streams_on(&transport, scope, &streams, &mut findings)
            });
            match inspected {
                ScopeInspection::Reachable {
                    client,
                    dead_letters,
                } => {
                    let reader = _reader::Reader::new(&runtime, consumer, gate, scope);
                    match reader.inspect_on(client, *dead_letters) {
                        Ok((reading, missing)) => {
                            findings.extend(missing.into_iter().map(|missing| {
                                format!(
                                    "the {} endpoint lacks {missing}; run instrukt install",
                                    scope.as_str()
                                )
                            }));
                            readings.push(reading);
                        }
                        Err(error) => {
                            findings.push(format!(
                                "the {} messaging endpoint: {error}",
                                scope.as_str()
                            ));
                            *inspected = ScopeInspection::Unreachable;
                            readings.push(serde_json::json!({
                                "consumer": consumer.name,
                                "scope": scope.as_str(),
                                "reachable": false,
                            }));
                        }
                    }
                }
                ScopeInspection::Unreachable => {
                    readings.push(serde_json::json!({
                        "consumer": consumer.name,
                        "scope": scope.as_str(),
                        "reachable": false,
                    }));
                }
            }
        }
    }
    if events {
        match crate::webhooks::missing_intake(config, &computer, &transport) {
            Ok(missing) => findings.extend(missing),
            Err(error) => findings.push(format!("the webhook intake queue: {error}")),
        }
    }
    if conversations {
        let conv = KeyedConsumerConfig::conversations();
        let slot = scope_slot(EventScope::Local);
        let already_checked_local = scopes[slot].is_some();
        let inspected = scopes[slot].get_or_insert_with(|| {
            let streams = [
                crate::transport::CONVERSATIONS_STREAM,
                EventScope::Local.dead_letters(),
                crate::transport::ADVISORY_STREAM,
            ];
            inspect_streams_on(&transport, EventScope::Local, &streams, &mut findings)
        });
        if already_checked_local && let ScopeInspection::Reachable { client, .. } = inspected {
            match client.stream_info(crate::transport::CONVERSATIONS_STREAM) {
                Ok(Some(_)) => {}
                Ok(None) => findings.push(format!(
                    "the {} endpoint lacks the stream {}; run instrukt install",
                    EventScope::Local.as_str(),
                    crate::transport::CONVERSATIONS_STREAM
                )),
                Err(error) => {
                    findings.push(format!(
                        "the {} messaging endpoint: {}",
                        EventScope::Local.as_str(),
                        TransportError::from(error)
                    ));
                    *inspected = ScopeInspection::Unreachable;
                }
            }
        }
        match inspected {
            ScopeInspection::Reachable {
                client,
                dead_letters,
            } => match _keyed::inspect_keyed_consumer(
                client,
                &conv,
                computer.as_str(),
                *dead_letters,
            ) {
                Ok((reading, missing)) => {
                    findings.extend(missing.into_iter().map(|missing| {
                        format!(
                            "the {} endpoint lacks {missing}; run instrukt install",
                            EventScope::Local.as_str()
                        )
                    }));
                    readings.push(reading);
                }
                Err(error) => {
                    findings.push(format!(
                        "the {} messaging endpoint: {error}",
                        EventScope::Local.as_str()
                    ));
                    *inspected = ScopeInspection::Unreachable;
                    readings.push(serde_json::json!({
                        "consumer": conv.name,
                        "scope": EventScope::Local.as_str(),
                        "reachable": false,
                    }));
                }
            },
            ScopeInspection::Unreachable => {
                readings.push(serde_json::json!({
                    "consumer": conv.name,
                    "scope": EventScope::Local.as_str(),
                    "reachable": false,
                }));
            }
        }
    }
    Ok((readings, findings))
}

/// Whether this computer's reader of `consumer` on `stream` acknowledged the
/// message at `sequence`: its acknowledged position is at or past it. A
/// stream that is no event stream, or a reader that does not exist, has
/// acknowledged nothing; an endpoint that cannot be read is a failure.
pub(crate) fn acknowledged(
    home: &instrukt_core::home::Home,
    consumer: &str,
    stream: &str,
    sequence: u64,
) -> anyhow::Result<bool> {
    let Some(scope) = EventScope::dlq_scope_of_stream(stream) else {
        return Ok(false);
    };
    let Some(computer) = instrukt_core::machine::existing_machine_id(home)? else {
        return Ok(false);
    };
    let config = instrukt_core::config::Configuration::load_global(home)?;
    let reader = EventTransport::from_config(&config)?
        .endpoint(scope)?
        .consumer_info(stream, &_reader::reader_name(consumer, computer.as_str()))?;
    Ok(reader.is_some_and(|reader| reader.ack_floor.stream_sequence >= sequence))
}

/// Every dead letter kept for the runner's readers, from each scope's
/// dead-letter stream.
pub(crate) fn dead_letters(
    config: &instrukt_core::config::Configuration,
) -> anyhow::Result<Vec<Value>> {
    let transport = EventTransport::from_config(config)?;
    let mut letters = Vec::new();
    for scope in [EventScope::Cluster, EventScope::Local] {
        letters.extend(_parking::read(&transport, scope)?);
    }
    Ok(letters)
}

#[cfg(test)]
mod tests {
    use super::_website_chat_reply::WEBSITE_CHAT_REPLY_CONSUMER;
    use super::*;
    use instrukt_core::fsx;

    #[test]
    fn tick_omits_hosted_connector_consumers_while_run_includes_them() {
        let dir = fsx::temp_dir(&tempfile::Builder::new()).expect("temp dir");
        let home = instrukt_core::home::Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let (tx, _rx) = tokio::sync::mpsc::channel(1);

        let tick_list = runner_consumers(
            &home,
            &state,
            tx.clone(),
            None,
            None,
            ChangeNoticeBox::default(),
            false,
        )
        .expect("tick consumers");
        assert!(
            tick_list
                .iter()
                .all(|c| c.name != WEBSITE_CHAT_REPLY_CONSUMER),
            "one-shot tick must not attach website-chat-reply consumer"
        );

        let run_list = runner_consumers(
            &home,
            &state,
            tx,
            None,
            None,
            ChangeNoticeBox::default(),
            true,
        )
        .expect("run consumers");
        assert!(
            run_list
                .iter()
                .any(|c| c.name == WEBSITE_CHAT_REPLY_CONSUMER),
            "long-lived run must attach website-chat-reply consumer"
        );
    }
}
