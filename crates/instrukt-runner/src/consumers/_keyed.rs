//! Keyed-concurrency pull consumer runtime
//! (`project/instrukt/spec/feature/runner/event-consumers`).
//!
//! Distinct keys execute concurrently on Tokio tasks up to `max_ack_pending`,
//! while messages sharing a key serialize active execution in FIFO order.
//! Both active and key-queued messages extend `ack_wait` with periodic
//! `AckKind::Progress` heartbeats rather than `Nak`ing for busy-key deferral,
//! because `Nak` increments JetStream's delivery counter and would falsely
//! exhaust `max_deliver`. On `KeyedOutcome::RetryAfter`, the runtime sends a
//! delayed `AckKind::Nak(Some(delay))` and immediately releases the key's
//! active slot so newer ready messages for the same key proceed ahead of the
//! deferred retry.

mod _scheduler;

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use async_nats::jetstream::{self, AckKind, consumer, message::StreamMessage};
use futures_util::{FutureExt, StreamExt};
use instrukt_core::fsx::LockGuard;
use jiff::Timestamp;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use _scheduler::{EnqueueDecision, KeyedScheduler};

use super::_parking::{self, ParkEntry};
use super::_reader::reader_name;
use super::{ConsumerError, HANDOVER_WAIT, RECOVERY_SWEEP, STALE_PENDING, TICK_ENTRY_BUDGET};
use crate::state::RunnerState;
use crate::transport::{
    ADVISORY_STREAM, CONVERSATIONS_CONSUMER, CONVERSATIONS_STREAM, EventScope, EventTransport,
    GIVE_UP_NOTICES, NatsClient, NatsError, TransportCoordinate, TransportError,
};

/// Default in-flight pull window for the `company-conversations` consumer.
pub const CONVERSATION_MAX_ACK_PENDING: i64 = 64;

/// Default total delivery cap for `company-conversations`: 1 initial attempt
/// plus `FAILED_RETRY_MAX_ATTEMPTS = 3` failed-turn retries.
pub const CONVERSATION_MAX_DELIVER: u32 = 4;

const NO_OUTCOME: &str = "attempts ran out without an outcome";
const PARK_RETRY_DELAY: Duration = Duration::from_secs(5);

/// Concurrency mode of a runner JetStream pull consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryMode {
    Serialized,
    Keyed {
        max_ack_pending: i64,
        max_deliver: u32,
    },
}

/// One message offered to a [`KeyedHandler`].
#[derive(Debug, Clone)]
pub struct KeyedDelivery {
    pub payload: Vec<u8>,
    pub sequence: u64,
    pub delivered: u64,
    pub published: Timestamp,
}

/// Disposition returned by [`KeyedHandler::handle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyedOutcome {
    Ack,
    /// Schedule a delayed retry after `delay`. `scheduled_at` must be sampled
    /// from the runner's clock before the handler commits any observable retry
    /// state so controlled-clock waiting anchors to that pre-commit timestamp.
    RetryAfter {
        delay: Duration,
        scheduled_at: Timestamp,
    },
    DeadLetter {
        failure: String,
    },
    Interrupted,
}

/// Handler plugged into [`KeyedConsumerRuntime`].
pub trait KeyedHandler: Send + Sync {
    fn key(&self, payload: &[u8]) -> Result<String, String>;

    /// Optional chronological order key for already-waiting items sharing a
    /// binding key (lower runs first; FIFO arrival order breaks ties or when
    /// `None`).
    fn order_key(&self, _payload: &[u8]) -> Option<i64> {
        None
    }

    fn handle(
        &self,
        delivery: KeyedDelivery,
        shutdown: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = KeyedOutcome> + Send + '_>>;

    fn on_exhausted(&self, payload: &[u8], failure: &str);
}

/// Configuration for one durable keyed-concurrency pull consumer.
#[derive(Debug, Clone)]
pub struct KeyedConsumerConfig {
    pub name: String,
    pub stream: String,
    pub scope: EventScope,
    pub max_ack_pending: i64,
    pub max_deliver: u32,
    pub ack_wait: Duration,
    /// When `true` (`INSTRUKT_NOW=@<path>` controlled clock), delayed retries
    /// release their key slot immediately and wait for the runner's controlled
    /// clock to reach `scheduled_at + delay` under `AckKind::Progress` before
    /// sending the JetStream `Nak`. Production runs leave this `false` and use
    /// native JetStream `AckKind::Nak(Some(delay))` directly.
    pub controlled_clock: bool,
}

impl KeyedConsumerConfig {
    pub fn conversations() -> Self {
        Self {
            name: CONVERSATIONS_CONSUMER.to_owned(),
            stream: CONVERSATIONS_STREAM.to_owned(),
            scope: EventScope::Local,
            max_ack_pending: CONVERSATION_MAX_ACK_PENDING,
            max_deliver: CONVERSATION_MAX_DELIVER,
            ack_wait: STALE_PENDING,
            controlled_clock: false,
        }
    }

    pub fn mode(&self) -> DeliveryMode {
        DeliveryMode::Keyed {
            max_ack_pending: self.max_ack_pending,
            max_deliver: self.max_deliver,
        }
    }

    pub fn durable(&self, computer: &str) -> String {
        reader_name(&self.name, computer)
    }

    pub fn parker(&self, computer: &str) -> String {
        format!("park-{}", self.durable(computer))
    }
}

/// Ensures the stream, durable keyed consumer, and advisory parker exist on
/// the server before producers publish.
pub fn prepare_keyed_consumer(
    transport: &EventTransport,
    config: &KeyedConsumerConfig,
    computer: &str,
) -> Result<NatsClient, ConsumerError> {
    let client = if config.stream == CONVERSATIONS_STREAM {
        transport.prepare_conversations()?
    } else {
        transport.prepare(config.scope)?
    };
    let durable = config.durable(computer);
    let parker = config.parker(computer);
    client
        .ensure_consumer(
            &config.stream,
            consumer::pull::Config {
                durable_name: Some(durable.clone()),
                deliver_policy: consumer::DeliverPolicy::New,
                ack_policy: consumer::AckPolicy::Explicit,
                ack_wait: config.ack_wait,
                max_deliver: i64::from(config.max_deliver),
                max_ack_pending: config.max_ack_pending,
                ..Default::default()
            },
        )
        .map_err(TransportError::from)?;
    client
        .ensure_consumer(
            ADVISORY_STREAM,
            consumer::pull::Config {
                durable_name: Some(parker),
                filter_subject: format!("{GIVE_UP_NOTICES}.{}.{durable}", config.stream),
                ack_policy: consumer::AckPolicy::Explicit,
                ..Default::default()
            },
        )
        .map_err(TransportError::from)?;
    Ok(client)
}

pub(super) fn inspect_keyed_consumer(
    client: &NatsClient,
    config: &KeyedConsumerConfig,
    computer: &str,
    dead_letters: Option<u64>,
) -> Result<(Value, Vec<String>), ConsumerError> {
    let transport = |error| ConsumerError::Transport(TransportError::from(error));
    let durable = config.durable(computer);
    let parker = config.parker(computer);
    let mut missing = Vec::new();
    if client
        .consumer_info(ADVISORY_STREAM, &parker)
        .map_err(transport)?
        .is_none()
    {
        missing.push(format!("the reader {parker}"));
    }
    let reader = client
        .consumer_info(&config.stream, &durable)
        .map_err(transport)?;
    let mut reading = json!({
        "consumer": config.name,
        "scope": config.scope.as_str(),
        "reachable": true,
        "stream": config.stream,
        "reader": null,
        "dead_letters": dead_letters,
    });
    match reader {
        Some(reader) => {
            reading["reader"] = durable.into();
            reading["position"] = reader.ack_floor.stream_sequence.into();
            reading["pending"] = reader.num_ack_pending.into();
            reading["lag"] = reader.num_pending.into();
        }
        None => missing.push(format!("the reader {durable}")),
    }
    Ok((reading, missing))
}

/// Runtime hosting one durable keyed-concurrency pull consumer.
#[derive(Clone)]
pub struct KeyedConsumerRuntime {
    state: RunnerState,
    transport: Arc<EventTransport>,
    computer: String,
    config: KeyedConsumerConfig,
    handler: Arc<dyn KeyedHandler>,
}

impl KeyedConsumerRuntime {
    pub fn new(
        state: RunnerState,
        transport: Arc<EventTransport>,
        computer: &str,
        config: KeyedConsumerConfig,
        handler: Arc<dyn KeyedHandler>,
    ) -> Result<Self, ConsumerError> {
        if config.name.trim().is_empty() {
            return Err(ConsumerError::Name(config.name));
        }
        Ok(Self {
            state,
            transport,
            computer: computer.into(),
            config,
            handler,
        })
    }

    pub fn config(&self) -> &KeyedConsumerConfig {
        &self.config
    }

    pub fn durable(&self) -> String {
        self.config.durable(&self.computer)
    }

    pub fn parker(&self) -> String {
        self.config.parker(&self.computer)
    }

    pub fn prepare(&self) -> Result<NatsClient, ConsumerError> {
        prepare_keyed_consumer(&self.transport, &self.config, &self.computer)
    }

    fn coordinate(&self, sequence: u64) -> TransportCoordinate {
        TransportCoordinate {
            source: self.transport.source(self.config.scope),
            stream: self.config.stream.clone(),
            entry_id: sequence.to_string(),
        }
    }

    fn lease(&self) -> Result<Option<LockGuard>, ConsumerError> {
        let path: PathBuf = self.state.home().state_dir().join("consumer-locks").join(
            crate::events::occurrence_id(&[
                &self.config.name,
                &self.config.stream,
                &self.transport.source(self.config.scope),
            ]),
        );
        Ok(LockGuard::try_acquire(&path).map_err(crate::state::StateError::from)?)
    }

    /// Starts the keyed pull-and-dispatch supervisor on the shared Tokio
    /// runtime. Hosted by `instrukt run` (never `instrukt tick`).
    pub fn start(
        &self,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Result<KeyedWorkers, ConsumerError> {
        self.start_with_on_prepared(clock, None)
    }

    pub(crate) fn start_with_on_prepared(
        &self,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
        on_prepared: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<KeyedWorkers, ConsumerError> {
        let rt = instrukt_outside::runtime::runtime().map_err(ConsumerError::Thread)?;
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let done_task = Arc::clone(&done);
        let runtime = self.clone();
        rt.spawn(async move {
            runtime.supervise(clock, shutdown_rx, on_prepared).await;
            let (lock, cvar) = &*done_task;
            let mut finished = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *finished = true;
            cvar.notify_all();
        });
        Ok(KeyedWorkers { shutdown_tx, done })
    }

    async fn supervise(
        self,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
        mut shutdown: watch::Receiver<bool>,
        on_prepared: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        while !*shutdown.borrow() {
            let rt = self.clone();
            let lease = match tokio::task::spawn_blocking(move || rt.lease()).await {
                Ok(Ok(Some(lease))) => lease,
                Ok(Ok(None)) => {
                    if wait_or_shutdown(&mut shutdown, RECOVERY_SWEEP).await {
                        break;
                    }
                    continue;
                }
                Ok(Err(error)) => {
                    tracing::warn!(event = "keyed_consumer_lease_failed", consumer = %self.config.name, %error);
                    if wait_or_shutdown(&mut shutdown, RECOVERY_SWEEP).await {
                        break;
                    }
                    continue;
                }
                Err(_) => break,
            };

            let rt = self.clone();
            let notify = on_prepared.clone();
            let client = match tokio::task::spawn_blocking(move || {
                let client = rt.prepare()?;
                if let Some(notify) = notify {
                    notify();
                }
                Ok::<_, ConsumerError>(client)
            })
            .await
            {
                Ok(Ok(client)) => client,
                Ok(Err(error)) => {
                    drop(lease);
                    tracing::warn!(event = "keyed_consumer_prepare_failed", consumer = %self.config.name, %error);
                    if wait_or_shutdown(&mut shutdown, RECOVERY_SWEEP).await {
                        break;
                    }
                    continue;
                }
                Err(_) => {
                    drop(lease);
                    break;
                }
            };

            let run_result = self.run_loop(&client, &clock, &mut shutdown).await;
            drop(lease);
            if let Err(error) = run_result {
                tracing::warn!(event = "keyed_consumer_loop_failed", consumer = %self.config.name, %error);
                if wait_or_shutdown(&mut shutdown, RECOVERY_SWEEP).await {
                    break;
                }
            }
        }
    }

    async fn run_loop(
        &self,
        client: &NatsClient,
        clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<(), ConsumerError> {
        let max_in_flight = usize::try_from(self.config.max_ack_pending)
            .unwrap_or(1)
            .max(1);
        let mut scheduler: KeyedScheduler<InFlightMessage> = KeyedScheduler::new(max_in_flight);
        let (done_tx, mut done_rx) = mpsc::unbounded_channel::<CompletedKey>();
        let mut active_tasks: usize = 0;
        let mut last_sweep = Instant::now()
            .checked_sub(RECOVERY_SWEEP)
            .unwrap_or_else(Instant::now);

        let pull_consumer: consumer::PullConsumer = client
            .jetstream()
            .get_stream_no_info(&self.config.stream)
            .await
            .map_err(|e| {
                ConsumerError::Transport(TransportError::Nats(NatsError::of("stream", &e)))
            })?
            .get_consumer(&self.durable())
            .await
            .map_err(|e| {
                ConsumerError::Transport(TransportError::Nats(NatsError::of("consumer", &*e)))
            })?;

        let dispatch = DispatchContext {
            client: client.clone(),
            clock: Arc::clone(clock),
            done_tx,
        };

        loop {
            if *shutdown.borrow() {
                break;
            }
            if last_sweep.elapsed() >= RECOVERY_SWEEP {
                self.sweep_advisories(client, clock()).await;
                last_sweep = Instant::now();
            }

            while let Ok(done) = done_rx.try_recv() {
                self.finish_and_promote(
                    &mut scheduler,
                    &mut active_tasks,
                    &dispatch,
                    done,
                    shutdown,
                );
            }

            let available = scheduler.available_slots();
            if available == 0 {
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => if *shutdown.borrow() { break; },
                    Some(done) = done_rx.recv() => {
                        self.finish_and_promote(&mut scheduler, &mut active_tasks, &dispatch, done, shutdown);
                    }
                }
                continue;
            }

            let mut batch = pull_consumer
                .batch()
                .max_messages(available)
                .expires(RECOVERY_SWEEP.min(Duration::from_millis(500)))
                .messages()
                .await
                .map_err(|e| {
                    ConsumerError::Transport(TransportError::Nats(NatsError::of("fetch", &e)))
                })?;

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => if *shutdown.borrow() { break; },
                    Some(done) = done_rx.recv() => {
                        self.finish_and_promote(&mut scheduler, &mut active_tasks, &dispatch, done, shutdown);
                    }
                    next = batch.next() => {
                        let Some(msg_res) = next else { break; };
                        let message = msg_res.map_err(|e| {
                            ConsumerError::Transport(TransportError::Nats(NatsError::Failed {
                                what: "fetch",
                                detail: e.to_string(),
                            }))
                        })?;
                        self.accept_pulled(message, &mut scheduler, &mut active_tasks, &dispatch, shutdown).await;
                        if scheduler.available_slots() == 0 {
                            break;
                        }
                    }
                }
            }
        }

        drop(scheduler);
        drop(dispatch);
        while active_tasks > 0 {
            if done_rx.recv().await.is_none() {
                break;
            }
            active_tasks = active_tasks.saturating_sub(1);
        }
        Ok(())
    }

    async fn sweep_advisories(&self, client: &NatsClient, now: Timestamp) {
        let rt = self.clone();
        let client = client.clone();
        if let Ok(Err(error)) =
            tokio::task::spawn_blocking(move || rt.park_given_up(&client, now)).await
        {
            tracing::warn!(event = "keyed_consumer_advisory_sweep_failed", consumer = %self.config.name, %error);
        }
    }

    fn finish_and_promote(
        &self,
        scheduler: &mut KeyedScheduler<InFlightMessage>,
        active_tasks: &mut usize,
        dispatch: &DispatchContext,
        done: CompletedKey,
        shutdown: &watch::Receiver<bool>,
    ) {
        *active_tasks = active_tasks.saturating_sub(1);
        if let Some((next_token, next_item)) = scheduler.complete(&done.key, done.token) {
            *active_tasks += 1;
            self.spawn_entry(dispatch, done.key, next_token, next_item, shutdown.clone());
        }
    }

    async fn accept_pulled(
        &self,
        message: jetstream::Message,
        scheduler: &mut KeyedScheduler<InFlightMessage>,
        active_tasks: &mut usize,
        dispatch: &DispatchContext,
        shutdown: &watch::Receiver<bool>,
    ) {
        let info = match message.info() {
            Ok(info) => info,
            Err(error) => {
                tracing::warn!(event = "keyed_message_info_failed", consumer = %self.config.name, %error);
                return;
            }
        };
        let sequence = info.stream_sequence;
        let delivered = u64::try_from(info.delivered).unwrap_or(u64::MAX);
        let published_ns = info.published.unix_timestamp_nanos();
        let published =
            Timestamp::from_nanosecond(published_ns).unwrap_or_else(|_| (dispatch.clock)());

        let key = match self.handler.key(&message.payload) {
            Ok(key) => key,
            Err(decode_failure) => {
                self.park_and_settle(
                    &dispatch.client,
                    &message,
                    ParkPayload {
                        sequence,
                        payload: Some(message.payload.to_vec()),
                        attempts: delivered,
                        first_attempt_at: stream_time(published_ns),
                        failure: format!("decode: {decode_failure}"),
                        now: (dispatch.clock)(),
                    },
                )
                .await;
                return;
            }
        };

        let order_key = self.handler.order_key(&message.payload);
        let message = Arc::new(message);
        let heartbeat_stop =
            spawn_progress_heartbeat(Arc::clone(&message), self.config.ack_wait, shutdown.clone());
        let item = InFlightMessage {
            message,
            sequence,
            delivered,
            published,
            published_ns,
            _heartbeat_stop: heartbeat_stop,
        };
        if let EnqueueDecision::RunNow { token, key, item } =
            scheduler.enqueue(key, order_key, item)
        {
            *active_tasks += 1;
            self.spawn_entry(dispatch, key, token, item, shutdown.clone());
        }
    }

    fn spawn_entry(
        &self,
        dispatch: &DispatchContext,
        key: String,
        token: u64,
        item: InFlightMessage,
        shutdown: watch::Receiver<bool>,
    ) {
        let runtime = self.clone();
        let client = dispatch.client.clone();
        let clock = Arc::clone(&dispatch.clock);
        let done_tx = dispatch.done_tx.clone();
        tokio::spawn(async move {
            let delivery = KeyedDelivery {
                payload: item.message.payload.to_vec(),
                sequence: item.sequence,
                delivered: item.delivered,
                published: item.published,
            };
            let handler_shutdown = shutdown.clone();
            let outcome =
                std::panic::AssertUnwindSafe(runtime.handler.handle(delivery, handler_shutdown))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|panic| {
                        let cause = panic
                            .downcast_ref::<&str>()
                            .map(|text| (*text).to_owned())
                            .or_else(|| panic.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "no message".to_owned());
                        KeyedOutcome::DeadLetter {
                            failure: format!("handler panicked: {cause}"),
                        }
                    });
            runtime
                .settle_outcome(&client, &clock, item, outcome, shutdown)
                .await;
            let _ = done_tx.send(CompletedKey { key, token });
        });
    }

    async fn settle_outcome(
        &self,
        client: &NatsClient,
        clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
        item: InFlightMessage,
        outcome: KeyedOutcome,
        mut shutdown: watch::Receiver<bool>,
    ) {
        match outcome {
            KeyedOutcome::Ack => {
                if let Err(error) = item.message.double_ack().await {
                    tracing::warn!(event = "keyed_ack_failed", consumer = %self.config.name, sequence = item.sequence, %error);
                }
            }
            KeyedOutcome::RetryAfter {
                delay,
                scheduled_at,
            } => {
                if item.delivered < u64::from(self.config.max_deliver) {
                    tracing::warn!(
                        event = "keyed_attempt_retry_scheduled",
                        consumer = %self.config.name,
                        sequence = item.sequence,
                        delivered = item.delivered,
                        delay_ms = delay.as_millis() as u64
                    );
                    if self.config.controlled_clock && !delay.is_zero() {
                        let target = scheduled_at
                            .checked_add(
                                jiff::SignedDuration::try_from(delay)
                                    .unwrap_or(jiff::SignedDuration::MAX),
                            )
                            .unwrap_or(Timestamp::MAX);
                        let clock = Arc::clone(clock);
                        let name = self.config.name.clone();
                        tokio::spawn(async move {
                            while clock() < target {
                                tokio::select! {
                                    biased;
                                    res = shutdown.changed() => {
                                        if res.is_err() || *shutdown.borrow() {
                                            break;
                                        }
                                    }
                                    () = tokio::time::sleep(Duration::from_millis(100)) => {}
                                }
                            }
                            let nak = if clock() >= target {
                                AckKind::Nak(Some(Duration::ZERO))
                            } else {
                                AckKind::Nak(Some(Duration::from_millis(250)))
                            };
                            if let Err(error) = item.message.ack_with(nak).await {
                                tracing::warn!(event = "keyed_nak_failed", consumer = %name, sequence = item.sequence, %error);
                            }
                            drop(item);
                        });
                    } else if let Err(error) =
                        item.message.ack_with(AckKind::Nak(Some(delay))).await
                    {
                        tracing::warn!(event = "keyed_nak_failed", consumer = %self.config.name, sequence = item.sequence, %error);
                    }
                } else {
                    let failure = "retries exhausted";
                    let handler = Arc::clone(&self.handler);
                    let payload = item.message.payload.to_vec();
                    let _ = tokio::task::spawn_blocking(move || {
                        handler.on_exhausted(&payload, failure)
                    })
                    .await;
                    self.park_and_settle(
                        client,
                        item.message.as_ref(),
                        ParkPayload {
                            sequence: item.sequence,
                            payload: Some(item.message.payload.to_vec()),
                            attempts: item.delivered,
                            first_attempt_at: stream_time(item.published_ns),
                            failure: failure.to_owned(),
                            now: clock(),
                        },
                    )
                    .await;
                }
            }
            KeyedOutcome::DeadLetter { failure } => {
                self.park_and_settle(
                    client,
                    item.message.as_ref(),
                    ParkPayload {
                        sequence: item.sequence,
                        payload: Some(item.message.payload.to_vec()),
                        attempts: item.delivered,
                        first_attempt_at: stream_time(item.published_ns),
                        failure,
                        now: clock(),
                    },
                )
                .await;
            }
            KeyedOutcome::Interrupted => {}
        }
    }

    async fn park_and_settle(
        &self,
        client: &NatsClient,
        message: &jetstream::Message,
        params: ParkPayload,
    ) {
        let sequence = params.sequence;
        let attempts = params.attempts;
        let parked = match self.park_payload(client, params).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    event = "keyed_dlq_park_failed",
                    consumer = %self.config.name,
                    sequence,
                    attempts,
                    %error
                );
                false
            }
        };
        let ack = ack_after_park_result(
            parked,
            attempts,
            self.config.max_deliver,
            self.config.ack_wait,
        );
        if let Err(error) = message.ack_with(ack).await {
            tracing::warn!(
                event = "keyed_dlq_settle_ack_failed",
                consumer = %self.config.name,
                sequence,
                parked,
                %error
            );
        }
    }

    async fn park_payload(
        &self,
        client: &NatsClient,
        params: ParkPayload,
    ) -> Result<(), ConsumerError> {
        let runtime = self.clone();
        let client = client.clone();
        tokio::task::spawn_blocking(move || runtime.park_payload_sync(&client, params))
            .await
            .map_err(|error| {
                ConsumerError::Thread(std::io::Error::other(format!(
                    "dlq park task failed: {error}"
                )))
            })?
    }

    fn park_payload_sync(
        &self,
        client: &NatsClient,
        params: ParkPayload,
    ) -> Result<(), ConsumerError> {
        let original = match params.payload.as_deref() {
            Some(bytes) => json!({ "raw_payload": bytes }),
            None => Value::Null,
        };
        let durable = self.durable();
        _parking::park_record(
            client,
            ParkEntry {
                state: &self.state,
                computer: &self.computer,
                consumer: &self.config.name,
                durable: &durable,
                scope: self.config.scope,
                coordinate: self.coordinate(params.sequence),
                original,
                attempts: params.attempts,
                first_attempt_at: params.first_attempt_at,
                failure: &params.failure,
                causation_id: None,
                is_dead_letter_announcement: false,
            },
            params.now,
        )
    }

    fn park_given_up(&self, client: &NatsClient, now: Timestamp) -> Result<(), ConsumerError> {
        let notices = client
            .fetch(ADVISORY_STREAM, &self.parker(), TICK_ENTRY_BUDGET, None)
            .map_err(TransportError::from)?;
        for notice in notices {
            let Some((sequence, deliveries)) = parse_advisory(&notice.payload, &self.config.stream)
            else {
                tracing::warn!(event = "give_up_notice_unreadable", consumer = %self.config.name);
                crate::transport::nats::acknowledge(&notice, AckKind::Ack)
                    .map_err(TransportError::from)?;
                continue;
            };
            let original: Option<StreamMessage> = client
                .message(&self.config.stream, sequence)
                .map_err(TransportError::from)?;
            if let Some(message) = original.as_ref() {
                self.handler.on_exhausted(&message.payload, NO_OUTCOME);
            }
            self.park_payload_sync(
                client,
                ParkPayload {
                    sequence,
                    payload: original.as_ref().map(|message| message.payload.to_vec()),
                    attempts: deliveries,
                    first_attempt_at: original
                        .as_ref()
                        .and_then(|message| stream_time(message.time.unix_timestamp_nanos())),
                    failure: NO_OUTCOME.to_owned(),
                    now,
                },
            )?;
            crate::transport::nats::acknowledge(&notice, AckKind::Ack)
                .map_err(TransportError::from)?;
        }
        Ok(())
    }
}

struct DispatchContext {
    client: NatsClient,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    done_tx: mpsc::UnboundedSender<CompletedKey>,
}

struct ParkPayload {
    sequence: u64,
    payload: Option<Vec<u8>>,
    attempts: u64,
    first_attempt_at: Option<String>,
    failure: String,
    now: Timestamp,
}

/// Handle to a running [`KeyedConsumerRuntime`]. Dropping it requests shutdown
/// and waits for the supervisor task to exit.
pub struct KeyedWorkers {
    shutdown_tx: watch::Sender<bool>,
    done: Arc<(Mutex<bool>, Condvar)>,
}

impl KeyedWorkers {
    pub fn request_stop(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub fn stop_for_handover(&self) -> bool {
        self.request_stop();
        let (lock, cvar) = &*self.done;
        let guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (guard, _) = cvar
            .wait_timeout_while(guard, HANDOVER_WAIT, |finished| !*finished)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard
    }
}

impl Drop for KeyedWorkers {
    fn drop(&mut self) {
        self.request_stop();
        let (lock, cvar) = &*self.done;
        let guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(
            cvar.wait_while(guard, |finished| !*finished)
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
    }
}

struct InFlightMessage {
    message: Arc<jetstream::Message>,
    sequence: u64,
    delivered: u64,
    published: Timestamp,
    published_ns: i128,
    _heartbeat_stop: oneshot::Sender<()>,
}

struct CompletedKey {
    key: String,
    token: u64,
}

fn spawn_progress_heartbeat(
    message: Arc<jetstream::Message>,
    ack_wait: Duration,
    mut shutdown: watch::Receiver<bool>,
) -> oneshot::Sender<()> {
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    let interval_dur = (ack_wait / 3).max(Duration::from_millis(50));
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval_dur);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                _ = shutdown.changed() => if *shutdown.borrow() { break; },
                _ = ticker.tick() => {
                    if message.ack_with(AckKind::Progress).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    stop_tx
}

async fn wait_or_shutdown(shutdown: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(duration) => *shutdown.borrow(),
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

fn stream_time(nanoseconds: i128) -> Option<String> {
    Timestamp::from_nanosecond(nanoseconds)
        .ok()
        .map(|time| time.to_string())
}

fn parse_advisory(payload: &[u8], expected_stream: &str) -> Option<(u64, u64)> {
    let facts: Value = serde_json::from_slice(payload).ok()?;
    let stream = facts.get("stream")?.as_str()?;
    if stream != expected_stream {
        return None;
    }
    let sequence = facts.get("stream_seq")?.as_u64()?;
    let deliveries = facts.get("deliveries").and_then(Value::as_u64).unwrap_or(0);
    Some((sequence, deliveries))
}

fn ack_after_park_result(
    parked: bool,
    attempts: u64,
    max_deliver: u32,
    ack_wait: Duration,
) -> AckKind {
    if parked {
        AckKind::Term
    } else if attempts < u64::from(max_deliver) {
        AckKind::Nak(Some(PARK_RETRY_DELAY.min(ack_wait)))
    } else {
        // Trigger JetStream's MAX_DELIVERIES advisory so `park_given_up`
        // retries durable parking rather than terminating and dropping the entry.
        AckKind::Nak(Some(Duration::ZERO))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advisory_parser_matches_expected_stream_only() {
        let payload = br#"{"stream":"INSTRUKT_CONVERSATIONS","stream_seq":42,"deliveries":4}"#;
        assert_eq!(parse_advisory(payload, CONVERSATIONS_STREAM), Some((42, 4)));
        assert_eq!(parse_advisory(payload, "INSTRUKT_LOCAL"), None);
        assert_eq!(parse_advisory(b"not json", CONVERSATIONS_STREAM), None);
    }

    #[test]
    fn ack_after_park_result_terminates_only_after_durable_park() {
        assert!(matches!(
            ack_after_park_result(true, 1, 4, Duration::from_secs(30)),
            AckKind::Term
        ));
        assert!(matches!(
            ack_after_park_result(false, 1, 4, Duration::from_secs(30)),
            AckKind::Nak(Some(delay)) if delay == PARK_RETRY_DELAY
        ));
        assert!(matches!(
            ack_after_park_result(false, 1, 4, Duration::from_millis(250)),
            AckKind::Nak(Some(delay)) if delay == Duration::from_millis(250)
        ));
        assert!(matches!(
            ack_after_park_result(false, 4, 4, Duration::from_secs(30)),
            AckKind::Nak(Some(delay)) if delay == Duration::ZERO
        ));
    }
}
