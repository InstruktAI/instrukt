//! Live turn-exit observation and terminal error settlement for
//! [`super::ConversationHandler`].
use std::sync::Arc;
use std::time::{Duration, Instant};

use instrukt_connector::{Attachment, Incoming, VoiceTranscript};
use instrukt_core::config::Admitted;
use instrukt_core::ids::RunId;
use instrukt_runner::consumers::{CONVERSATION_MAX_DELIVER, KeyedDelivery, KeyedOutcome};
use instrukt_runner::runtime::{Presence, RuntimeAdapter, Thread};
use instrukt_runner::state::RunnerState;
use tokio::sync::watch;

use super::super::_attachments::{
    AttachmentPrepUnavailable, PreparedAttachment, prepare_attachments,
};
use super::super::_binding::ValidatedIncoming;
use super::super::_delivery::{
    HealthyWait, continue_on_next_choice, presence_finding_text, retry_delay,
};
use super::super::_outbound::split;
use super::super::_store::{
    AttemptStatus, Conversation, TurnKey, TurnRecord, clear_rejected_dispatch, load_turn,
    mark_retry_pending, mark_settled, record_observed_run, record_voice_echo_attempted,
    record_waiting_failure, reread, set_binding_failure, upsert_settled_terminal_error,
};
use super::super::_turns::{
    EVICTED_WITHOUT_REPLY_CAUSE, FAILED_TURN_CAUSE, IDLE_WITHOUT_REPLY_CAUSE,
    RETRY_EXHAUSTED_CAUSE, STANDARD_ERROR_REPLY, TurnObservation, UNOBSERVED_GRACE_EXPIRED_CAUSE,
    classify_turn, find_recent_turn,
};
use super::super::{ConversationError, LOG_TARGET};
use super::{
    CachedAttachments, ConversationHandler, ObserveOutcome, RETRY_POLL, TURN_POLL, sleep_or_stop,
};

pub(super) struct AttachmentPrepRequest<'a> {
    pub delivery: &'a KeyedDelivery,
    pub admitted_gen: &'a Arc<Admitted>,
    pub binding: &'a Conversation,
    pub k: &'a TurnKey<'a>,
    pub incoming: &'a Incoming,
    pub effective: &'a [Attachment],
}

pub(super) struct VoiceEchoRequest<'a> {
    pub admitted_gen: &'a Admitted,
    pub validated: &'a ValidatedIncoming,
    pub k: &'a TurnKey<'a>,
    pub incoming: &'a Incoming,
    pub voice_display_name: Option<&'a str>,
    pub attachments: &'a [PreparedAttachment],
    pub existing: Option<&'a TurnRecord>,
}

impl ConversationHandler {
    pub(super) async fn echo_prepared_voice(&self, req: VoiceEchoRequest<'_>) {
        let VoiceEchoRequest {
            admitted_gen,
            validated,
            k,
            incoming,
            voice_display_name,
            attachments,
            existing,
        } = req;
        let transcripts: Vec<&str> = attachments
            .iter()
            .filter_map(|item| match item {
                PreparedAttachment::Transcribed { transcript, .. } if !transcript.is_empty() => {
                    Some(transcript.as_str())
                }
                _ => None,
            })
            .collect();
        if transcripts.is_empty() {
            return;
        }
        if existing.is_some_and(|turn| turn.voice_echo_attempted_at.is_some()) {
            return;
        }
        let connector = match self.connectors.open(admitted_gen, k.company, k.connector) {
            Ok(connector) => connector,
            Err(error) => {
                tracing::warn!(
                    target: LOG_TARGET,
                    event = "conversation_voice_transcript_echo_failed",
                    company = %k.company,
                    connector = k.connector,
                    conversation = k.conversation,
                    message = k.message,
                    %error,
                );
                return;
            }
        };
        if !connector.supports_voice_transcript() {
            return;
        }
        if !self
            .ephemeral
            .claim_voice_echo(k.company, k.connector, k.conversation, k.message)
        {
            return;
        }
        let result = connector
            .post_voice_transcript(
                &validated.provider_conversation,
                VoiceTranscript {
                    speaker: voice_display_name,
                    transcripts: &transcripts,
                },
                validated.request_context(),
            )
            .await;
        if let Err(error) = record_voice_echo_attempted(
            &RunnerState::new(&self.home),
            k,
            &incoming.sender,
            incoming.is_direct,
            self.now(),
        ) {
            tracing::warn!(
                target: LOG_TARGET,
                event = "conversation_voice_transcript_echo_record_failed",
                company = %k.company,
                connector = k.connector,
                conversation = k.conversation,
                message = k.message,
                %error,
            );
        }
        if let Err(error) = result {
            tracing::warn!(
                target: LOG_TARGET,
                event = "conversation_voice_transcript_echo_failed",
                company = %k.company,
                connector = k.connector,
                conversation = k.conversation,
                message = k.message,
                %error,
            );
        }
    }
    pub(super) async fn prepare_attachments_cached(
        &self,
        req: AttachmentPrepRequest<'_>,
        cached: &mut Option<CachedAttachments>,
    ) -> Result<Arc<[PreparedAttachment]>, KeyedOutcome> {
        let AttachmentPrepRequest {
            delivery,
            admitted_gen,
            binding,
            k,
            incoming,
            effective,
        } = req;
        if let Some(entry) = cached.as_ref()
            && Arc::ptr_eq(&entry.admitted, admitted_gen)
            && entry.effective.as_slice() == effective
        {
            return Ok(Arc::clone(&entry.prepared));
        }
        if effective.is_empty() {
            let empty: Arc<[PreparedAttachment]> = Arc::from([]);
            *cached = Some(CachedAttachments {
                admitted: Arc::clone(admitted_gen),
                effective: Vec::new(),
                prepared: Arc::clone(&empty),
            });
            return Ok(empty);
        }
        let validated = match self.validate_incoming(admitted_gen, k.company, incoming) {
            Ok(validated) => validated,
            Err(error) => {
                self.clear_ephemeral(k);
                return Err(KeyedOutcome::DeadLetter {
                    failure: error.to_string(),
                });
            }
        };
        let runtime_limits = admitted_gen
            .global()
            .runner_runtime()
            .ok()
            .and_then(|decl| decl.turn_files);
        let prepared = match self.connectors.open(admitted_gen, k.company, k.connector) {
            Ok(connector) => {
                prepare_attachments(
                    connector.as_ref(),
                    self.transcriber.as_ref(),
                    admitted_gen.llm_transcription(),
                    runtime_limits.as_ref(),
                    k,
                    effective,
                    validated.request_context(),
                )
                .await
            }
            Err(error) => Err(AttachmentPrepUnavailable {
                cause: error.cause,
                wait: error.wait,
            }),
        };
        match prepared {
            Ok(prepared) => {
                let shared: Arc<[PreparedAttachment]> = Arc::from(prepared);
                *cached = Some(CachedAttachments {
                    admitted: Arc::clone(admitted_gen),
                    effective: effective.to_vec(),
                    prepared: Arc::clone(&shared),
                });
                Ok(shared)
            }
            Err(unavailable) => {
                tracing::warn!(
                    target: LOG_TARGET,
                    event = "conversation_attachment_prep_unavailable",
                    company = %k.company,
                    connector = k.connector,
                    conversation = k.conversation,
                    message = k.message,
                    cause = %unavailable.cause,
                );
                if delivery.delivered < u64::from(CONVERSATION_MAX_DELIVER) {
                    let state = RunnerState::new(&self.home);
                    let scheduled_at = self.now();
                    self.mark_outage_at(k, scheduled_at);
                    if let Err(error) = record_waiting_failure(
                        &state,
                        k,
                        &incoming.sender,
                        incoming.is_direct,
                        &unavailable.cause,
                        scheduled_at,
                    ) {
                        tracing::warn!(
                            target: LOG_TARGET,
                            event = "conversation_waiting_failure_record_failed",
                            company = %k.company,
                            connector = k.connector,
                            conversation = k.conversation,
                            message = k.message,
                            %error,
                        );
                    }
                    let base = retry_delay(delivery.delivered.saturating_sub(1) as u32);
                    let gate_wait = unavailable.wait.as_ref().map_or(Duration::ZERO, |wait| {
                        wait.until().saturating_duration_since(Instant::now())
                    });
                    Err(KeyedOutcome::RetryAfter {
                        delay: base.max(gate_wait),
                        scheduled_at,
                    })
                } else {
                    let failure = self
                        .settle_terminal_failure(binding, k, incoming, &unavailable.cause)
                        .await;
                    Err(KeyedOutcome::DeadLetter { failure })
                }
            }
        }
    }

    pub(super) fn settle_if_replied(
        &self,
        state: &RunnerState,
        k: &TurnKey<'_>,
        fallback: &TurnRecord,
    ) -> bool {
        let latest = load_turn(state, k)
            .ok()
            .flatten()
            .unwrap_or_else(|| fallback.clone());
        if latest.replied_at.is_some() {
            let _ = mark_settled(state, k, None, self.now());
            self.clear_ephemeral(k);
            return true;
        }
        false
    }

    pub(super) async fn observe_until_exit(
        &self,
        delivery: &KeyedDelivery,
        mut binding: Conversation,
        incoming: &Incoming,
        shutdown: &mut watch::Receiver<bool>,
    ) -> ObserveOutcome {
        let state = RunnerState::new(&self.home);
        let (company, connector) = (binding.company.clone(), binding.connector.clone());
        let k = TurnKey {
            company: &company,
            connector: &connector,
            conversation: &incoming.conversation,
            message: &incoming.message,
        };
        let attempt_started = self.now();

        loop {
            if *shutdown.borrow() {
                return ObserveOutcome::Finish(KeyedOutcome::Interrupted);
            }
            let Some(turn) = (match load_turn(&state, &k) {
                Ok(turn) => turn,
                Err(_) => {
                    if sleep_or_stop(Instant::now() + TURN_POLL, shutdown).await {
                        return ObserveOutcome::Finish(KeyedOutcome::Interrupted);
                    }
                    continue;
                }
            }) else {
                self.clear_ephemeral(&k);
                return ObserveOutcome::Finish(KeyedOutcome::Ack);
            };
            if turn.attempt_status == AttemptStatus::Settled {
                self.clear_ephemeral(&k);
                return ObserveOutcome::Finish(KeyedOutcome::Ack);
            }
            if turn.replied_at.is_some() {
                self.clear_ephemeral(&k);
            }
            if let Ok(Some(refreshed)) = reread(&state, &binding) {
                binding = refreshed;
            }
            let Some(session) = binding.session.clone() else {
                return ObserveOutcome::Redispatch;
            };
            let admitted_gen = self.current.get();
            let adapter = match self.adapter(&admitted_gen) {
                Ok(adapter) => adapter,
                Err(error) => {
                    if self
                        .pause_binding_outage(
                            &state,
                            &binding,
                            &k,
                            &error.to_string(),
                            TURN_POLL,
                            shutdown,
                        )
                        .await
                    {
                        return ObserveOutcome::Finish(KeyedOutcome::Interrupted);
                    }
                    continue;
                }
            };
            let (adapter_read, session_read) = (Arc::clone(&adapter), session.clone());
            let thread = match tokio::task::spawn_blocking(move || {
                adapter_read.read_state(&session_read)
            })
            .await
            {
                Ok(Ok(thread)) => thread,
                Ok(Err(error)) => {
                    let cause = adapter
                        .diagnostic("conversation turn observation", &error)
                        .to_string();
                    tracing::warn!(target: LOG_TARGET, event = "conversation_turn_unobserved", company = %company, connector = %connector, key = %binding.semantic_key, error = %cause);
                    if self
                        .pause_binding_outage(&state, &binding, &k, &cause, TURN_POLL, shutdown)
                        .await
                    {
                        return ObserveOutcome::Finish(KeyedOutcome::Interrupted);
                    }
                    continue;
                }
                Err(_) => return ObserveOutcome::Finish(KeyedOutcome::Interrupted),
            };

            if thread.presence() != Presence::Present {
                if self.settle_if_replied(&state, &k, &turn) {
                    return ObserveOutcome::Finish(KeyedOutcome::Ack);
                }
                if matches!(thread.presence(), Presence::Archived | Presence::Absent) {
                    self.trigger_succession((*admitted_gen).clone(), adapter, binding.clone())
                        .await;
                    let _ = clear_rejected_dispatch(
                        &state,
                        &k,
                        Some("re-delivering after session succession"),
                        self.now(),
                    );
                    return ObserveOutcome::Redispatch;
                }
                let finding = presence_finding_text(
                    &self.home,
                    adapter.as_ref(),
                    &binding.semantic_key,
                    &session,
                    thread.presence(),
                );
                if self
                    .pause_binding_outage(&state, &binding, &k, &finding, RETRY_POLL, shutdown)
                    .await
                {
                    return ObserveOutcome::Finish(KeyedOutcome::Interrupted);
                }
                continue;
            }

            let _ = set_binding_failure(&state, &binding, None);
            let now = self.now();
            match classify_turn(&turn, &thread, now, attempt_started) {
                TurnObservation::Active { run_id } => {
                    if turn.observed_run_id.as_deref() != Some(run_id.as_str()) {
                        let _ = record_observed_run(&state, &k, run_id.as_str(), now);
                    }
                    if turn.replied_at.is_none() {
                        self.attach_active(
                            &k,
                            &binding.conversation,
                            &session,
                            turn.dispatch_command_id.as_deref(),
                        );
                    }
                    if sleep_or_stop(Instant::now() + TURN_POLL, shutdown).await {
                        return ObserveOutcome::Finish(KeyedOutcome::Interrupted);
                    }
                }
                TurnObservation::PreStart => {
                    if turn.replied_at.is_none() {
                        self.ephemeral.clear_unavailable(
                            k.company,
                            k.connector,
                            k.conversation,
                            k.message,
                        );
                    }
                    if sleep_or_stop(Instant::now() + TURN_POLL, shutdown).await {
                        return ObserveOutcome::Finish(KeyedOutcome::Interrupted);
                    }
                }
                obs @ (TurnObservation::Completed
                | TurnObservation::Evicted
                | TurnObservation::UnobservedGraceExpired) => {
                    if self.settle_if_replied(&state, &k, &turn) {
                        return ObserveOutcome::Finish(KeyedOutcome::Ack);
                    }
                    let cause = match obs {
                        TurnObservation::Completed => IDLE_WITHOUT_REPLY_CAUSE,
                        TurnObservation::Evicted => EVICTED_WITHOUT_REPLY_CAUSE,
                        _ => UNOBSERVED_GRACE_EXPIRED_CAUSE,
                    };
                    self.settle_terminal_failure(&binding, &k, incoming, cause)
                        .await;
                    return ObserveOutcome::Finish(KeyedOutcome::Ack);
                }
                TurnObservation::Failed => {
                    if self.settle_if_replied(&state, &k, &turn) {
                        return ObserveOutcome::Finish(KeyedOutcome::Ack);
                    }
                    let failed =
                        find_recent_turn(&turn, &thread.recent_turns).map(|run| run.run_id.clone());
                    if let Some(run) = failed
                        && self
                            .goes_on_elsewhere(&admitted_gen, &adapter, &binding, thread, run)
                            .await
                    {
                        if sleep_or_stop(Instant::now() + TURN_POLL, shutdown).await {
                            return ObserveOutcome::Finish(KeyedOutcome::Interrupted);
                        }
                        continue;
                    }
                    if delivery.delivered < u64::from(CONVERSATION_MAX_DELIVER) {
                        let delay = retry_delay(
                            u32::try_from(delivery.delivered.saturating_sub(1)).unwrap_or(u32::MAX),
                        );
                        let scheduled_at = self.now();
                        let _ = mark_retry_pending(&state, &k, FAILED_TURN_CAUSE, scheduled_at);
                        self.mark_outage(&k);
                        return ObserveOutcome::Finish(KeyedOutcome::RetryAfter {
                            delay,
                            scheduled_at,
                        });
                    }
                    let failure = self
                        .settle_terminal_failure(&binding, &k, incoming, RETRY_EXHAUSTED_CAUSE)
                        .await;
                    return ObserveOutcome::Finish(KeyedOutcome::DeadLetter { failure });
                }
            }
        }
    }

    /// Whether `run`, the member's failed turn, goes on on the role's next
    /// choice because it ended on the quota of the one it had. The turn is
    /// the same one: no delivery is spent on it.
    async fn goes_on_elsewhere(
        &self,
        admitted: &Arc<Admitted>,
        adapter: &Arc<dyn RuntimeAdapter>,
        binding: &Conversation,
        thread: Thread,
        run: RunId,
    ) -> bool {
        let session = thread.session.clone();
        let key = binding.semantic_key.clone();
        let (home, admitted, adapter, binding, now) = (
            self.home.clone(),
            Arc::clone(admitted),
            Arc::clone(adapter),
            binding.clone(),
            self.now(),
        );
        let moved = tokio::task::spawn_blocking(move || {
            continue_on_next_choice(
                &home,
                &admitted,
                adapter.as_ref(),
                &binding,
                &thread,
                &run,
                now,
            )
        })
        .await;
        match moved {
            Ok(Ok(Some(selection))) => {
                tracing::info!(target: LOG_TARGET, event = "conversation_turn_continued", key, %session, profile = %selection.profile, model = %selection.model);
                true
            }
            Ok(Ok(None)) => false,
            Ok(Err(error)) => {
                tracing::warn!(target: LOG_TARGET, event = "conversation_turn_not_continued", key, %session, %error);
                false
            }
            Err(error) => {
                tracing::error!(target: LOG_TARGET, event = "conversation_turn_not_continued", key, %session, %error);
                false
            }
        }
    }

    fn record_terminal_settlement(
        &self,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        cause: &str,
        post_err: Option<ConversationError>,
        now: jiff::Timestamp,
    ) -> (String, bool) {
        let recorded = match post_err {
            Some(err) => {
                tracing::warn!(target: LOG_TARGET, event = "conversation_error_reply_failed", company = %k.company, connector = k.connector, conversation = k.conversation, message = k.message, error = %err);
                format!("{cause}; standard error reply failed: {err}")
            }
            None => cause.to_owned(),
        };
        let state = RunnerState::new(&self.home);
        let settled = upsert_settled_terminal_error(
            &state,
            k,
            &incoming.sender,
            incoming.is_direct,
            &recorded,
            now,
        )
        .unwrap_or(false);
        self.clear_ephemeral(k);
        let claimed = settled
            && self
                .ephemeral
                .claim_anomaly(k.company, k.connector, k.conversation, k.message);
        (recorded, claimed)
    }

    fn prepare_anomaly_notification(
        &self,
        admitted: &Admitted,
        reference: &str,
        now: jiff::Timestamp,
    ) -> PendingAnomalyNotification {
        let config = admitted.global().clone();
        let session_lookup = notify_configured(&config)
            .then(|| instrukt_core::ids::SessionRef::parse(reference).ok())
            .flatten()
            .and_then(|session| {
                self.adapter(admitted)
                    .ok()
                    .map(|adapter| (adapter, session))
            });
        PendingAnomalyNotification {
            home: self.home.clone(),
            config,
            env: self.env.clone(),
            alert_ports: self.alert_ports.clone(),
            session_lookup,
            reference: reference.to_owned(),
            now,
        }
    }

    pub(super) fn finish_terminal_settlement(
        &self,
        admitted: &Admitted,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        reference: &str,
        cause: &str,
        post_err: Option<ConversationError>,
    ) -> String {
        let now = self.now();
        let (recorded, claimed) =
            self.record_terminal_settlement(k, incoming, cause, post_err, now);
        if claimed {
            self.prepare_anomaly_notification(admitted, reference, now)
                .deliver();
        }
        recorded
    }

    pub(super) async fn settle_terminal_failure(
        &self,
        binding: &Conversation,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        cause: &str,
    ) -> String {
        let reference = binding
            .session
            .as_ref()
            .map_or_else(|| binding.semantic_key.clone(), ToString::to_string);
        let admitted = self.current.get();
        let post_err = match self.validate_incoming(&admitted, k.company, incoming) {
            Ok(validated) => match self.connectors.open(&admitted, k.company, k.connector) {
                Ok(connector) => {
                    let parts = split(STANDARD_ERROR_REPLY, connector.limits().message_chars);
                    let mut err = None;
                    for (index, part) in parts.iter().enumerate() {
                        if index > 0
                            && let Err(e) =
                                self.validate_incoming(&self.current.get(), k.company, incoming)
                        {
                            err = Some(e);
                            break;
                        }
                        if let Err(e) = connector
                            .answer(
                                &validated.provider_conversation,
                                part,
                                None,
                                validated.request_context(),
                            )
                            .await
                        {
                            err = Some(ConversationError::Refused(e.cause));
                            break;
                        }
                    }
                    err
                }
                Err(error) => Some(ConversationError::from(error)),
            },
            Err(error) => Some(error),
        };
        let now = self.now();
        let (recorded, claimed) =
            self.record_terminal_settlement(k, incoming, cause, post_err, now);
        if claimed {
            let pending = self.prepare_anomaly_notification(&admitted, &reference, now);
            if let Err(error) = tokio::task::spawn_blocking(move || pending.deliver()).await {
                // Terminal settlement is already committed in SQLite; log a panicked
                // or cancelled blocking notification task rather than discarding it.
                tracing::warn!(
                    target: LOG_TARGET,
                    event = "conversation_anomaly_notify_task_failed",
                    company = %k.company,
                    connector = k.connector,
                    conversation = k.conversation,
                    message = k.message,
                    error = %error,
                );
            }
        }
        recorded
    }
}

struct PendingAnomalyNotification {
    home: instrukt_core::home::Home,
    config: instrukt_core::config::Configuration,
    env: instrukt_core::config::Env,
    alert_ports: Option<Arc<dyn instrukt_runner::interfaces::CompanyPorts>>,
    session_lookup: Option<(
        Arc<dyn instrukt_runner::runtime::RuntimeAdapter>,
        instrukt_core::ids::SessionRef,
    )>,
    reference: String,
    now: jiff::Timestamp,
}

impl PendingAnomalyNotification {
    fn deliver(self) {
        let deep_link = self.session_lookup.and_then(|(adapter, session)| {
            instrukt_runner::anomaly::best_effort_thread_link(adapter.as_ref(), &session)
        });
        instrukt_runner::anomaly::notify(
            &self.home,
            &self.config,
            &self.env,
            self.alert_ports.as_deref(),
            &self.reference,
            deep_link.as_deref(),
            self.now,
        );
    }
}

fn notify_configured(config: &instrukt_core::config::Configuration) -> bool {
    matches!(
        config.runner_notify(),
        Ok(instrukt_core::config::Notify::Command(_) | instrukt_core::config::Notify::Connector(_))
    )
}

/// Grace window before a healthy wait behind a busy session emits a structured
/// `WARN` and surfaces its waiting state in `instrukt events status`.
pub(super) const HEALTHY_WAIT_WARN_AFTER: jiff::SignedDuration =
    jiff::SignedDuration::from_secs(15);
/// Throttle interval between repeated `WARN` logs for the same waiting state.
pub(super) const HEALTHY_WAIT_WARN_INTERVAL: jiff::SignedDuration =
    jiff::SignedDuration::from_secs(60);

#[derive(Debug, Default)]
pub(super) struct HealthyWaitTracker {
    started_at: Option<jiff::Timestamp>,
    last_warned_at: Option<jiff::Timestamp>,
    last_detail: Option<HealthyWait>,
}

impl HealthyWaitTracker {
    pub(super) fn reset(&mut self) {
        self.started_at = None;
        self.last_warned_at = None;
        self.last_detail = None;
    }

    /// Observe one `DispatchStep::WaitHealthy` iteration at `now`.
    /// Returns `Some((waited_secs, status_note))` when the grace threshold has
    /// elapsed and either this is the first report, the observed wait detail
    /// changed, or the throttle interval has elapsed since the previous report.
    pub(super) fn observe(
        &mut self,
        now: jiff::Timestamp,
        detail: Option<&HealthyWait>,
    ) -> Option<(i64, String)> {
        let started = match self.started_at {
            Some(ts) if now >= ts => ts,
            _ => {
                self.started_at = Some(now);
                self.last_warned_at = None;
                self.last_detail = detail.cloned();
                return None;
            }
        };
        let elapsed = now.duration_since(started);
        if elapsed < HEALTHY_WAIT_WARN_AFTER {
            return None;
        }
        let detail_changed = self.last_detail.as_ref() != detail;
        let throttle_elapsed = self.last_warned_at.is_none_or(|prev| {
            now < prev || now.duration_since(prev) >= HEALTHY_WAIT_WARN_INTERVAL
        });
        if !detail_changed && !throttle_elapsed {
            return None;
        }
        self.last_warned_at = Some(now);
        self.last_detail = detail.cloned();
        let note = match detail {
            Some(wait) => format!(
                "waiting for bound session {} (state: {}, native_status: {})",
                wait.session, wait.state, wait.native_status
            ),
            None => "waiting for bound session succession to settle".to_owned(),
        };
        Some((elapsed.as_secs(), note))
    }
}

impl ConversationHandler {
    pub(super) fn observe_healthy_wait(
        &self,
        state: &RunnerState,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        tracker: &mut HealthyWaitTracker,
        detail: Option<&HealthyWait>,
    ) {
        let now = self.now();
        let Some((waited_secs, wait_note)) = tracker.observe(now, detail) else {
            return;
        };
        let session_label = detail
            .map(|w| w.session.to_string())
            .unwrap_or_else(|| "succession".to_owned());
        let state_label = detail.map_or("succession", |w| w.state.as_str());
        let native_status = detail.map_or("pending", |w| w.native_status.as_str());
        tracing::warn!(
            target: LOG_TARGET,
            event = "conversation_delivery_waiting",
            company = %k.company,
            connector = k.connector,
            conversation = k.conversation,
            message_id = k.message,
            session = %session_label,
            state = state_label,
            native_status = native_status,
            waited_secs,
            "waiting for bound conversation session before delivering message"
        );
        // Surface the prolonged healthy wait in `instrukt events status`
        // without opening an unavailable outage interval for the member.
        let _ = record_waiting_failure(
            state,
            k,
            &incoming.sender,
            incoming.is_direct,
            &wait_note,
            now,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::ids::SessionRef;
    use instrukt_runner::runtime::SessionState;
    use jiff::{SignedDuration, Timestamp};

    #[test]
    fn healthy_wait_tracker_respects_grace_throttle_and_detail_changes() {
        let session: SessionRef = "t3:thread-busy".parse().unwrap();
        let running = HealthyWait {
            session: session.clone(),
            state: SessionState::Running,
            native_status: "running".into(),
        };
        let needs_input = HealthyWait {
            session,
            state: SessionState::NeedsInput,
            native_status: "waiting_for_approval".into(),
        };
        let t0: Timestamp = "2026-12-21T14:00:00Z".parse().unwrap();
        let mut tracker = HealthyWaitTracker::default();

        assert!(tracker.observe(t0, Some(&running)).is_none());
        assert!(
            tracker
                .observe(
                    t0 + HEALTHY_WAIT_WARN_AFTER - SignedDuration::from_secs(1),
                    Some(&running),
                )
                .is_none()
        );

        let (waited, note) = tracker
            .observe(t0 + HEALTHY_WAIT_WARN_AFTER, Some(&running))
            .expect("should warn at grace threshold");
        assert_eq!(waited, HEALTHY_WAIT_WARN_AFTER.as_secs());
        assert!(note.contains("state: running") && note.contains("native_status: running"));

        assert!(
            tracker
                .observe(
                    t0 + HEALTHY_WAIT_WARN_AFTER + HEALTHY_WAIT_WARN_INTERVAL
                        - SignedDuration::from_secs(1),
                    Some(&running),
                )
                .is_none()
        );

        let (_, changed_note) = tracker
            .observe(
                t0 + HEALTHY_WAIT_WARN_AFTER + SignedDuration::from_secs(5),
                Some(&needs_input),
            )
            .expect("state change should report immediately");
        assert!(
            changed_note.contains("state: needs-input")
                && changed_note.contains("native_status: waiting_for_approval")
        );

        assert!(
            tracker
                .observe(
                    t0 + HEALTHY_WAIT_WARN_AFTER
                        + SignedDuration::from_secs(5)
                        + HEALTHY_WAIT_WARN_INTERVAL,
                    Some(&needs_input),
                )
                .is_some()
        );

        tracker.reset();
        assert!(
            tracker
                .observe(t0 + SignedDuration::from_secs(200), Some(&running))
                .is_none()
        );
    }
}
