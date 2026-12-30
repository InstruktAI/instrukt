//! Keyed-concurrency JetStream handler (`DeliveryMode::Keyed`) for company
//! inbound conversations (`INSTRUKT_CONVERSATIONS`).
mod _edit;
mod _observe;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use instrukt_connector::{
    Admission, CHANNEL_AGENTS, ConnectorError, Incoming, RefusalReason, Sender,
};
use instrukt_core::config::{Admitted, ConnectorAdmit, Current, Env, SessionScope};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
use instrukt_outside::Wait;
use instrukt_runner::consumers::{KeyedDelivery, KeyedHandler, KeyedOutcome};
use instrukt_runner::runtime::{Presence, RuntimeAdapter, RuntimeRegistry, SendEvidence};
use instrukt_runner::state::RunnerState;
use jiff::Timestamp;
use tokio::sync::watch;

use crate::connector_host::{Connectors, declared_values};

use super::_attachments::{PreparedAttachment, turn_files};
use super::_binding::{
    ValidatedIncoming, current_push_registration, provider_conversation, storage_conversation,
    validate_incoming_context,
};
use super::_channel::{ChannelCall, capture_channel};
use super::_context::{CaptureScope, Captured, capture as capture_context, effective_attachments};
use super::_delivery::{
    DeliveryContext, DispatchStep, ReplaySend, diagnostic_for, dispatch_once_blocking,
    execute_succeed, frame_delivery, is_rejected_send, replay_dispatched_send,
};
use super::_ephemeral::{ActiveTurnRef, EphemeralTracker};
use super::_intake::InboundConversationMessage;
use super::_outbound::{post_direct_pieces, split};
use super::_store::{
    AttemptStatus, Conversation, TurnKey, TurnRecord, binding_key_for, claim_edit,
    clear_rejected_dispatch, delete_undispatched_turn, ensure_binding, ensure_channel_binding, key,
    load_turn, lock, micros, record_waiting_failure, set_binding_failure,
};
use super::_transcribe::Transcriber;
use super::_turns::{
    STANDARD_ERROR_REPLY, TURN_AWAY, TURN_AWAY_NOT_ADMIN, find_recent_turn, matches_active,
};
use super::_visitor::{PublicVisitorContext, VisitorRuntimeDeps, process_public_visitor_message};
use super::{ConversationError, LOG_TARGET};

const TURN_POLL: Duration = Duration::from_millis(250);
const RETRY_POLL: Duration = Duration::from_secs(2);
const READY_POLL: Duration = Duration::from_millis(100);

/// Keyed JetStream handler owning inbound company conversation delivery.
pub struct ConversationHandler {
    home: Home,
    current: Current,
    connectors: Arc<dyn Connectors>,
    transcriber: Arc<dyn Transcriber>,
    ephemeral: Arc<EphemeralTracker>,
    alert_ports: Option<Arc<dyn instrukt_runner::interfaces::CompanyPorts>>,
    env: Env,
    runtimes: Arc<RuntimeRegistry>,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    session_attribution: Option<Arc<dyn instrukt_runner::interfaces::SessionAttribution>>,
    visitor_deps: VisitorRuntimeDeps,
}

pub(super) struct HandlerArgs {
    pub home: Home,
    pub current: Current,
    pub connectors: Arc<dyn Connectors>,
    pub transcriber: Arc<dyn Transcriber>,
    pub ephemeral: Arc<EphemeralTracker>,
    pub alert_ports: Option<Arc<dyn instrukt_runner::interfaces::CompanyPorts>>,
    pub env: Env,
    pub runtimes: Arc<RuntimeRegistry>,
    pub clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    pub session_attribution: Option<Arc<dyn instrukt_runner::interfaces::SessionAttribution>>,
}

pub struct PublicVisitorHandlerArgs {
    pub home: Home,
    pub current: Current,
    pub connectors: Arc<dyn Connectors>,
    pub env: Env,
    pub runtimes: Arc<RuntimeRegistry>,
    pub clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    pub visitor_deps: VisitorRuntimeDeps,
}

impl ConversationHandler {
    /// Constructs a [`ConversationHandler`] with explicit visitor dependencies
    /// (container driver, MCP executor, activity sink, SMTP test CA, and
    /// verification base URL) for real-boundary visitor-assistance flows.
    pub fn with_public_visitor_args(args: PublicVisitorHandlerArgs) -> Self {
        let gate = instrukt_outside::Gate::new(
            Arc::clone(&args.clock),
            Arc::new(Instant::now),
            instrukt_outside::Report::to(|_| {}),
        );
        let transcriber = Arc::new(super::_transcribe::OpenAiTranscriber::new(
            gate,
            args.visitor_deps.meter.clone(),
        ));
        Self {
            home: args.home,
            current: args.current,
            connectors: args.connectors,
            transcriber,
            ephemeral: Arc::new(EphemeralTracker::new()),
            alert_ports: None,
            env: args.env,
            runtimes: args.runtimes,
            clock: args.clock,
            session_attribution: None,
            visitor_deps: args.visitor_deps,
        }
    }

    pub(super) fn new(args: HandlerArgs) -> Self {
        Self {
            home: args.home,
            current: args.current,
            connectors: args.connectors,
            transcriber: args.transcriber,
            ephemeral: args.ephemeral,
            alert_ports: args.alert_ports,
            env: args.env,
            runtimes: args.runtimes,
            clock: args.clock,
            session_attribution: args.session_attribution,
            visitor_deps: VisitorRuntimeDeps::default(),
        }
    }

    pub fn with_visitor_deps(mut self, deps: VisitorRuntimeDeps) -> Self {
        self.visitor_deps = deps;
        self
    }

    fn now(&self) -> Timestamp {
        (self.clock)()
    }

    fn adapter(&self, admitted: &Admitted) -> Result<Arc<dyn RuntimeAdapter>, ConversationError> {
        Ok(self
            .runtimes
            .adapter(admitted.global().runner_runtime()?.name(), &self.env)?)
    }

    fn connector_policy(
        &self,
        admitted: &Admitted,
        company: &ProjectSlug,
        connector: &str,
    ) -> Option<(RoleName, ConnectorAdmit, SessionScope)> {
        admitted
            .company(company)
            .and_then(|c| c.connectors.iter().find(|entry| entry.key == connector))
            .map(|entry| (entry.role.clone(), entry.admit, entry.session_scope))
    }

    /// The channel whose one agent `incoming` goes to. A message whose turn was
    /// dispatched stays with the agent that has it; every other goes where the
    /// company's settings send it now.
    fn serving_channel(
        &self,
        admitted: &Admitted,
        company: &ProjectSlug,
        incoming: &Incoming,
        turn: Option<&TurnRecord>,
    ) -> Option<String> {
        if let Some(turn) = turn.filter(|turn| turn.boundary.is_some()) {
            return turn.channel.clone();
        }
        let channel = incoming.channel.as_ref()?;
        let declared = admitted
            .company(company)?
            .connectors
            .iter()
            .find(|entry| entry.key == incoming.connector)?;
        declared_values(&declared.entry)
            .set(CHANNEL_AGENTS)?
            .contains(channel)
            .then(|| channel.clone())
    }

    pub(super) fn validate_incoming(
        &self,
        admitted: &Admitted,
        company: &ProjectSlug,
        incoming: &Incoming,
    ) -> Result<ValidatedIncoming, ConversationError> {
        let expected_reg = current_push_registration(admitted, company, &incoming.connector)?;
        validate_incoming_context(incoming, expected_reg.as_deref())
    }

    fn clear_ephemeral(&self, k: &TurnKey<'_>) {
        self.ephemeral
            .clear_message(k.company, k.connector, k.conversation, k.message);
    }

    fn mark_outage(&self, k: &TurnKey<'_>) {
        self.mark_outage_at(k, self.now());
    }

    fn mark_outage_at(&self, k: &TurnKey<'_>, at: Timestamp) {
        self.ephemeral
            .mark_unavailable(k.company, k.connector, k.conversation, k.message, at);
    }

    fn attach_active(
        &self,
        k: &TurnKey<'_>,
        binding_conversation: &str,
        session: &SessionRef,
        input_id: Option<&str>,
    ) {
        self.ephemeral.set_active_turn(
            k.company,
            k.connector,
            k.conversation,
            k.message,
            ActiveTurnRef {
                binding_conversation,
                session,
                input_id,
            },
        );
    }

    async fn wait_for_ready(
        &self,
        company: &ProjectSlug,
        connector: &str,
        shutdown: &mut watch::Receiver<bool>,
    ) -> bool {
        loop {
            if *shutdown.borrow() {
                return false;
            }
            let admitted = self.current.get();
            if self.connectors.ready(&admitted, company, connector)
                && self
                    .connector_policy(&admitted, company, connector)
                    .is_some()
            {
                return true;
            }
            if sleep_or_stop(Instant::now() + READY_POLL, shutdown).await {
                return false;
            }
        }
    }

    async fn admit_sender(
        &self,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        shutdown: &mut watch::Receiver<bool>,
    ) -> AdmitOutcome {
        let state = RunnerState::new(&self.home);
        loop {
            if *shutdown.borrow() {
                return AdmitOutcome::Interrupted;
            }
            let admitted_gen = self.current.get();
            let Some((_, admit_policy, _)) =
                self.connector_policy(&admitted_gen, k.company, k.connector)
            else {
                if sleep_or_stop(Instant::now() + READY_POLL, shutdown).await {
                    return AdmitOutcome::Interrupted;
                }
                continue;
            };
            let validated = match self.validate_incoming(&admitted_gen, k.company, incoming) {
                Ok(validated) => validated,
                Err(error) => {
                    let _ = delete_undispatched_turn(&state, k);
                    self.clear_ephemeral(k);
                    return AdmitOutcome::Invalid(error.to_string());
                }
            };
            let connector = match self.connectors.open(&admitted_gen, k.company, k.connector) {
                Ok(connector) => connector,
                Err(error) => {
                    let _ = record_waiting_failure(
                        &state,
                        k,
                        &incoming.sender,
                        incoming.is_direct,
                        &error.to_string(),
                        self.now(),
                    );
                    if sleep_or_stop(wait_until(error.wait.as_ref()), shutdown).await {
                        return AdmitOutcome::Interrupted;
                    }
                    continue;
                }
            };
            let delivery_admission = connector.admit_for_delivery(&incoming.sender).await;
            match classify_admission(delivery_admission.admission, admit_policy) {
                AdmitDecision::Admitted(sender) => {
                    return AdmitOutcome::Admitted(AdmittedSender {
                        sender,
                        voice_display_name: delivery_admission.speaker_display_name,
                    });
                }
                AdmitDecision::Refused(reason) => {
                    let _ = delete_undispatched_turn(&state, k);
                    self.clear_ephemeral(k);
                    if self.ephemeral.claim_refusal(
                        k.company,
                        k.connector,
                        k.conversation,
                        &incoming.sender,
                        reason,
                    ) {
                        let text = match reason {
                            RefusalReason::NotOwn => TURN_AWAY,
                            RefusalReason::NotAdmin => TURN_AWAY_NOT_ADMIN,
                        };
                        if let Err(error) = connector
                            .turn_away(
                                &validated.provider_conversation,
                                text,
                                validated.request_context(),
                            )
                            .await
                        {
                            tracing::warn!(target: LOG_TARGET, event = "conversation_refusal_post_failed", company = %k.company, connector = k.connector, conversation = k.conversation, reason = reason.as_str(), %error);
                        }
                    }
                    tracing::info!(target: LOG_TARGET, event = "conversation_sender_refused", company = %k.company, connector = k.connector, conversation = k.conversation, reason = reason.as_str());
                    return AdmitOutcome::Refused;
                }
                AdmitDecision::Waiting(error) => {
                    let _ = record_waiting_failure(
                        &state,
                        k,
                        &incoming.sender,
                        incoming.is_direct,
                        &error.to_string(),
                        self.now(),
                    );
                    if sleep_or_stop(wait_until(error.wait.as_ref()), shutdown).await {
                        return AdmitOutcome::Interrupted;
                    }
                }
            }
        }
    }

    async fn capture_cached(
        &self,
        admitted_gen: &Arc<Admitted>,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        binding: &Conversation,
        cached: &mut Option<CachedCapture>,
        shutdown: &mut watch::Receiver<bool>,
    ) -> CaptureOutcome {
        let receiving_session = binding.session.as_ref();
        if let Some(entry) = cached.as_ref()
            && Arc::ptr_eq(&entry.admitted, admitted_gen)
            && entry.receiver.as_ref() == receiving_session
        {
            return CaptureOutcome::Captured(entry.captured.clone());
        }
        let state = RunnerState::new(&self.home);
        loop {
            if *shutdown.borrow() {
                return CaptureOutcome::Interrupted;
            }
            let current_gen = self.current.get();
            let validated = match self.validate_incoming(&current_gen, k.company, incoming) {
                Ok(validated) => validated,
                Err(error) => return CaptureOutcome::Invalid(error.to_string()),
            };
            let result = match self.connectors.open(&current_gen, k.company, k.connector) {
                Ok(connector) => {
                    let scope = CaptureScope {
                        company: k.company,
                        connector: k.connector,
                        conversation: k.conversation,
                        message: k.message,
                        receiving_session,
                    };
                    match binding.channel() {
                        Some(channel) => {
                            let call = ChannelCall {
                                channel,
                                root: incoming.thread.as_deref().unwrap_or(k.message),
                                written_at: incoming.written_at,
                                version_at: incoming.occurred_at(),
                                now: self.now(),
                            };
                            capture_channel(connector.as_ref(), &state, scope, call, &incoming.text)
                                .await
                        }
                        None => {
                            capture_context(
                                connector.as_ref(),
                                scope,
                                &incoming.text,
                                validated
                                    .request_context()
                                    .with_incoming_attachments(&incoming.attachments),
                            )
                            .await
                        }
                    }
                }
                Err(error) => Err(error),
            };
            match result {
                Ok(captured) => {
                    *cached = Some(CachedCapture {
                        admitted: current_gen,
                        receiver: receiving_session.cloned(),
                        captured: captured.clone(),
                    });
                    return CaptureOutcome::Captured(captured);
                }
                Err(error) => {
                    let now = self.now();
                    self.mark_outage_at(k, now);
                    let _ = record_waiting_failure(
                        &state,
                        k,
                        &incoming.sender,
                        incoming.is_direct,
                        &error.to_string(),
                        now,
                    );
                    if sleep_or_stop(wait_until(error.wait.as_ref()), shutdown).await {
                        return CaptureOutcome::Interrupted;
                    }
                }
            }
        }
    }

    async fn pause_after_outage(
        &self,
        state: &RunnerState,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        cause: &str,
        shutdown: &mut watch::Receiver<bool>,
    ) -> bool {
        tracing::warn!(target: LOG_TARGET, event = "conversation_delivery_failed", company = %k.company, connector = k.connector, conversation = k.conversation, message = k.message, error = %cause);
        let now = self.now();
        self.mark_outage_at(k, now);
        let _ = record_waiting_failure(state, k, &incoming.sender, incoming.is_direct, cause, now);
        sleep_or_stop(Instant::now() + RETRY_POLL, shutdown).await
    }

    async fn pause_binding_outage(
        &self,
        state: &RunnerState,
        binding: &Conversation,
        k: &TurnKey<'_>,
        cause: &str,
        delay: Duration,
        shutdown: &mut watch::Receiver<bool>,
    ) -> bool {
        self.mark_outage(k);
        let _ = set_binding_failure(state, binding, Some(cause));
        sleep_or_stop(Instant::now() + delay, shutdown).await
    }

    async fn dispatch_or_reattach(
        &self,
        delivery: &KeyedDelivery,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        admitted_sender: &AdmittedSender,
        shutdown: &mut watch::Receiver<bool>,
    ) -> DispatchLoopOutcome {
        let sender = &admitted_sender.sender;
        let state = RunnerState::new(&self.home);
        let mut cached_capture: Option<CachedCapture> = None;
        let mut cached_attachments: Option<CachedAttachments> = None;
        let mut wait_tracker = _observe::HealthyWaitTracker::default();

        loop {
            if *shutdown.borrow() {
                return DispatchLoopOutcome::Interrupted;
            }
            let admitted_gen = self.current.get();
            let Some((role, _, scope)) =
                self.connector_policy(&admitted_gen, k.company, k.connector)
            else {
                if sleep_or_stop(Instant::now() + READY_POLL, shutdown).await {
                    return DispatchLoopOutcome::Interrupted;
                }
                continue;
            };
            let validated = match self.validate_incoming(&admitted_gen, k.company, incoming) {
                Ok(validated) => validated,
                Err(error) => {
                    self.clear_ephemeral(k);
                    return DispatchLoopOutcome::Finish(KeyedOutcome::DeadLetter {
                        failure: error.to_string(),
                    });
                }
            };
            let adapter = match self.adapter(&admitted_gen) {
                Ok(adapter) => adapter,
                Err(error) => {
                    if self
                        .pause_after_outage(&state, k, incoming, &error.to_string(), shutdown)
                        .await
                    {
                        return DispatchLoopOutcome::Interrupted;
                    }
                    continue;
                }
            };
            let existing = match load_turn(&state, k) {
                Ok(turn) => turn,
                Err(error) => {
                    if self
                        .pause_after_outage(&state, k, incoming, &error.to_string(), shutdown)
                        .await
                    {
                        return DispatchLoopOutcome::Interrupted;
                    }
                    continue;
                }
            };
            let bound =
                match self.serving_channel(&admitted_gen, k.company, incoming, existing.as_ref()) {
                    Some(channel) => {
                        ensure_channel_binding(&state, k.company, k.connector, &channel, &role)
                    }
                    None => ensure_binding(
                        &state,
                        k.company,
                        k.connector,
                        k.conversation,
                        validated.registration.as_deref(),
                        &role,
                        scope,
                    ),
                };
            let binding = match bound {
                Ok(binding) => binding,
                Err(error) => {
                    if self
                        .pause_after_outage(&state, k, incoming, &error.to_string(), shutdown)
                        .await
                    {
                        return DispatchLoopOutcome::Interrupted;
                    }
                    continue;
                }
            };
            if let Some(ref turn) = existing {
                if turn.attempt_status == AttemptStatus::Settled {
                    return DispatchLoopOutcome::AlreadySettled;
                }
                if turn.attempt_status == AttemptStatus::Dispatched && binding.session.is_some() {
                    if turn.replied_at.is_some() {
                        self.clear_ephemeral(k);
                        return DispatchLoopOutcome::Attached(binding);
                    }
                    match self
                        .reattach_dispatched(
                            ReattachArgs {
                                delivery,
                                state: &state,
                                admitted_gen: &admitted_gen,
                                adapter: &adapter,
                                binding: &binding,
                                turn,
                                key: k,
                                incoming,
                                sender,
                            },
                            &mut cached_capture,
                            &mut cached_attachments,
                            shutdown,
                        )
                        .await
                    {
                        ReattachDecision::Attached(updated) => {
                            return DispatchLoopOutcome::Attached(updated);
                        }
                        ReattachDecision::RetryLoop => continue,
                        ReattachDecision::Finish(outcome) => {
                            return DispatchLoopOutcome::Finish(outcome);
                        }
                        ReattachDecision::Interrupted => return DispatchLoopOutcome::Interrupted,
                    }
                }
            }

            let captured = match self
                .capture_cached(
                    &admitted_gen,
                    k,
                    incoming,
                    &binding,
                    &mut cached_capture,
                    shutdown,
                )
                .await
            {
                CaptureOutcome::Captured(captured) => captured,
                CaptureOutcome::Invalid(failure) => {
                    self.clear_ephemeral(k);
                    return DispatchLoopOutcome::Finish(KeyedOutcome::DeadLetter { failure });
                }
                CaptureOutcome::Interrupted => return DispatchLoopOutcome::Interrupted,
            };
            let effective = effective_attachments(&captured, incoming);
            let attachments = match self
                .prepare_attachments_cached(
                    _observe::AttachmentPrepRequest {
                        delivery,
                        admitted_gen: &admitted_gen,
                        binding: &binding,
                        k,
                        incoming,
                        effective,
                    },
                    &mut cached_attachments,
                )
                .await
            {
                Ok(attachments) => attachments,
                Err(outcome) => return DispatchLoopOutcome::Finish(outcome),
            };
            let framed =
                match frame_delivery(&state, &binding, incoming, sender, &captured, &attachments) {
                    Ok(framed) => framed,
                    Err(error) => {
                        if self
                            .pause_after_outage(&state, k, incoming, &error.to_string(), shutdown)
                            .await
                        {
                            return DispatchLoopOutcome::Interrupted;
                        }
                        continue;
                    }
                };

            self.echo_prepared_voice(_observe::VoiceEchoRequest {
                admitted_gen: &admitted_gen,
                validated: &validated,
                k,
                incoming,
                voice_display_name: admitted_sender.voice_display_name.as_deref(),
                attachments: &attachments,
                existing: existing.as_ref(),
            })
            .await;

            let files = turn_files(&attachments);
            let (home, admitted_clone, incoming_clone, sender_clone, now) = (
                self.home.clone(),
                admitted_gen.clone(),
                incoming.clone(),
                sender.clone(),
                self.now(),
            );
            let attribution = self.session_attribution.clone();
            let step = tokio::task::spawn_blocking(move || {
                dispatch_once_blocking(&DeliveryContext {
                    home: &home,
                    admitted: &admitted_clone,
                    adapter: adapter.as_ref(),
                    binding: &binding,
                    incoming: &incoming_clone,
                    sender: &sender_clone,
                    framed: &framed,
                    turn_files: &files,
                    now,
                    session_attribution: attribution.as_deref(),
                })
            })
            .await;

            match step {
                Ok(DispatchStep::Dispatched {
                    binding,
                    session,
                    command_id,
                }) => {
                    self.attach_active(k, &binding.conversation, &session, command_id.as_deref());
                    return DispatchLoopOutcome::Attached(*binding);
                }
                Ok(DispatchStep::ReceiverChanged) => {
                    wait_tracker.reset();
                    cached_capture = None;
                    continue;
                }
                Ok(DispatchStep::WaitHealthy(detail)) => {
                    self.observe_healthy_wait(
                        &state,
                        k,
                        incoming,
                        &mut wait_tracker,
                        detail.as_ref(),
                    );
                    if sleep_or_stop(Instant::now() + TURN_POLL, shutdown).await {
                        return DispatchLoopOutcome::Interrupted;
                    }
                }
                Ok(DispatchStep::Failed(cause)) => {
                    wait_tracker.reset();
                    if self
                        .pause_after_outage(&state, k, incoming, &cause, shutdown)
                        .await
                    {
                        return DispatchLoopOutcome::Interrupted;
                    }
                }
                Err(join_err) => {
                    wait_tracker.reset();
                    if self
                        .pause_after_outage(
                            &state,
                            k,
                            incoming,
                            &format!("dispatch task failed: {join_err}"),
                            shutdown,
                        )
                        .await
                    {
                        return DispatchLoopOutcome::Interrupted;
                    }
                }
            }
        }
    }

    async fn trigger_succession(
        &self,
        admitted: Admitted,
        adapter: Arc<dyn RuntimeAdapter>,
        binding: Conversation,
    ) {
        let (home, now, attribution) = (
            self.home.clone(),
            self.now(),
            self.session_attribution.clone(),
        );
        let _ = tokio::task::spawn_blocking(move || {
            let st = RunnerState::new(&home);
            if let Ok(_guard) = lock(&home, &binding) {
                let _ = execute_succeed(
                    &home,
                    &admitted,
                    adapter.as_ref(),
                    &st,
                    &binding,
                    now,
                    attribution.as_deref(),
                );
            }
        })
        .await;
    }

    async fn reattach_dispatched(
        &self,
        args: ReattachArgs<'_>,
        cached_capture: &mut Option<CachedCapture>,
        cached_attachments: &mut Option<CachedAttachments>,
        shutdown: &mut watch::Receiver<bool>,
    ) -> ReattachDecision {
        let ReattachArgs {
            delivery,
            state,
            admitted_gen,
            adapter,
            binding,
            turn,
            key: k,
            incoming,
            sender,
        } = args;
        let Some(session) = binding.session.clone() else {
            return ReattachDecision::RetryLoop;
        };
        let (adapter_read, session_read) = (Arc::clone(adapter), session.clone());
        let thread =
            match tokio::task::spawn_blocking(move || adapter_read.read_state(&session_read)).await
            {
                Ok(Ok(thread)) => thread,
                Ok(Err(error)) => {
                    let cause = adapter
                        .diagnostic("conversation turn observation", &error)
                        .to_string();
                    return if self
                        .pause_binding_outage(state, binding, k, &cause, RETRY_POLL, shutdown)
                        .await
                    {
                        ReattachDecision::Interrupted
                    } else {
                        ReattachDecision::RetryLoop
                    };
                }
                Err(_) => return ReattachDecision::Interrupted,
            };
        if thread.presence() != Presence::Present {
            if matches!(thread.presence(), Presence::Archived | Presence::Absent) {
                self.trigger_succession(
                    (**admitted_gen).clone(),
                    Arc::clone(adapter),
                    binding.clone(),
                )
                .await;
                let _ = clear_rejected_dispatch(
                    state,
                    k,
                    Some("re-attaching after session succession"),
                    self.now(),
                );
            } else {
                self.mark_outage(k);
                if sleep_or_stop(Instant::now() + RETRY_POLL, shutdown).await {
                    return ReattachDecision::Interrupted;
                }
            }
            return ReattachDecision::RetryLoop;
        }
        if matches_active(turn, &thread)
            || find_recent_turn(turn, &thread.recent_turns).is_some()
            || turn.observed_run_id.is_some()
        {
            self.attach_active(
                k,
                &binding.conversation,
                &session,
                turn.dispatch_command_id.as_deref(),
            );
            return ReattachDecision::Attached(binding.clone());
        }
        let Some(cmd_id) = turn.dispatch_command_id.clone() else {
            return ReattachDecision::Attached(binding.clone());
        };
        let captured = match self
            .capture_cached(admitted_gen, k, incoming, binding, cached_capture, shutdown)
            .await
        {
            CaptureOutcome::Captured(captured) => captured,
            CaptureOutcome::Invalid(failure) => {
                self.clear_ephemeral(k);
                return ReattachDecision::Finish(KeyedOutcome::DeadLetter { failure });
            }
            CaptureOutcome::Interrupted => return ReattachDecision::Interrupted,
        };
        let effective = effective_attachments(&captured, incoming);
        let attachments = match self
            .prepare_attachments_cached(
                _observe::AttachmentPrepRequest {
                    delivery,
                    admitted_gen,
                    binding,
                    k,
                    incoming,
                    effective,
                },
                cached_attachments,
            )
            .await
        {
            Ok(attachments) => attachments,
            Err(outcome) => return ReattachDecision::Finish(outcome),
        };
        let framed = match frame_delivery(state, binding, incoming, sender, &captured, &attachments)
        {
            Ok(framed) => framed,
            Err(error) => {
                return if self
                    .pause_after_outage(state, k, incoming, &error.to_string(), shutdown)
                    .await
                {
                    ReattachDecision::Interrupted
                } else {
                    ReattachDecision::RetryLoop
                };
            }
        };
        let content = match turn.boundary.as_deref() {
            Some(existing_boundary) => framed.content.replace(&framed.boundary, existing_boundary),
            None => framed.content,
        };
        let (adapter_obs, session_obs, cmd_obs, content_obs) = (
            Arc::clone(adapter),
            session.clone(),
            cmd_id.clone(),
            content.clone(),
        );
        match tokio::task::spawn_blocking(move || {
            adapter_obs.observe_send(&session_obs, &content_obs, Some(&cmd_obs))
        })
        .await
        {
            Ok(Ok(
                SendEvidence::Accepted | SendEvidence::Presence(_) | SendEvidence::Unresolved,
            )) => {
                self.attach_active(k, &binding.conversation, &session, Some(&cmd_id));
                ReattachDecision::Attached(binding.clone())
            }
            Ok(Ok(SendEvidence::IdleWithoutInput)) => {
                let files = turn_files(&attachments);
                let (conversation, message) = (k.conversation.to_owned(), k.message.to_owned());
                let gives = framed.channel.map(|context| context.given);
                let (home, adapter_replay, binding_clone, session_replay, cmd_replay, now) = (
                    self.home.clone(),
                    Arc::clone(adapter),
                    binding.clone(),
                    session.clone(),
                    cmd_id.clone(),
                    self.now(),
                );
                match tokio::task::spawn_blocking(move || {
                    let _guard = lock(&home, &binding_clone)?;
                    replay_dispatched_send(&ReplaySend {
                        home: &home,
                        adapter: adapter_replay.as_ref(),
                        binding: &binding_clone,
                        session: &session_replay,
                        command_id: &cmd_replay,
                        message: TurnKey {
                            company: &binding_clone.company,
                            connector: &binding_clone.connector,
                            conversation: &conversation,
                            message: &message,
                        },
                        gives: gives.as_deref(),
                        content: &content,
                        turn_files: &files,
                        now,
                    })
                })
                .await
                {
                    Ok(Ok(())) => {
                        self.attach_active(k, &binding.conversation, &session, Some(&cmd_id));
                        ReattachDecision::Attached(binding.clone())
                    }
                    Ok(Err(error)) => {
                        let cause = diagnostic_for(adapter.as_ref(), &error);
                        if is_rejected_send(adapter.as_ref(), &session, &error) {
                            let _ = clear_rejected_dispatch(state, k, Some(&cause), self.now());
                            if sleep_or_stop(Instant::now() + RETRY_POLL, shutdown).await {
                                ReattachDecision::Interrupted
                            } else {
                                ReattachDecision::RetryLoop
                            }
                        } else if self
                            .pause_after_outage(state, k, incoming, &cause, shutdown)
                            .await
                        {
                            ReattachDecision::Interrupted
                        } else {
                            ReattachDecision::RetryLoop
                        }
                    }
                    Err(_) => ReattachDecision::Interrupted,
                }
            }
            Ok(Err(error)) => {
                let cause = adapter
                    .diagnostic("conversation delivery", &error)
                    .to_string();
                if self
                    .pause_after_outage(state, k, incoming, &cause, shutdown)
                    .await
                {
                    ReattachDecision::Interrupted
                } else {
                    ReattachDecision::RetryLoop
                }
            }
            Err(_) => ReattachDecision::Interrupted,
        }
    }
}

impl KeyedHandler for ConversationHandler {
    fn key(&self, payload: &[u8]) -> Result<String, String> {
        let wire: InboundConversationMessage = serde_json::from_slice(payload)
            .map_err(|err| format!("invalid conversation message: {err}"))?;
        let company = ProjectSlug::parse(&wire.company)
            .map_err(|err| format!("invalid company `{}`: {err}", wire.company))?;
        let admitted = self.current.get();
        let policy = self.connector_policy(&admitted, &company, &wire.incoming.connector);
        let registration = wire.incoming.registration.as_deref();
        let storage_conv = storage_conversation(&wire.incoming.conversation, registration)
            .map_err(|err| err.to_string())?;
        if wire.visitor_trigger.is_some()
            || policy
                .as_ref()
                .is_some_and(|(_, admit, _)| *admit == ConnectorAdmit::PublicVisitors)
        {
            return Ok(format!(
                "visitor:{company}:{}:{storage_conv}:{}",
                wire.incoming.connector, wire.incoming.sender
            ));
        }
        let scope = policy.map_or(SessionScope::Conversation, |(_, _, scope)| scope);
        let state = RunnerState::new(&self.home);
        let turn = load_turn(
            &state,
            &TurnKey {
                company: &company,
                connector: &wire.incoming.connector,
                conversation: &storage_conv,
                message: &wire.incoming.message,
            },
        )
        .map_err(|err| err.to_string())?;
        if let Some(channel) =
            self.serving_channel(&admitted, &company, &wire.incoming, turn.as_ref())
        {
            return Ok(key(&company, &wire.incoming.connector, &channel));
        }
        binding_key_for(
            &state,
            &company,
            &wire.incoming.connector,
            &storage_conv,
            registration,
            scope,
        )
        .map_err(|err| err.to_string())
    }

    fn order_key(&self, payload: &[u8]) -> Option<i64> {
        let wire: InboundConversationMessage = serde_json::from_slice(payload).ok()?;
        Some(micros(wire.incoming.occurred_at()))
    }

    fn handle(
        &self,
        delivery: KeyedDelivery,
        mut shutdown: watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = KeyedOutcome> + Send + '_>> {
        Box::pin(async move {
            let wire: InboundConversationMessage = match serde_json::from_slice(&delivery.payload) {
                Ok(wire) => wire,
                Err(error) => {
                    return KeyedOutcome::DeadLetter {
                        failure: format!("invalid conversation message payload: {error}"),
                    };
                }
            };
            let company = match ProjectSlug::parse(&wire.company) {
                Ok(company) => company,
                Err(error) => {
                    return KeyedOutcome::DeadLetter {
                        failure: format!("invalid company slug `{}`: {error}", wire.company),
                    };
                }
            };
            let mut incoming = wire.incoming;
            let visitor_trigger = wire.visitor_trigger;
            if let Some(reg) = incoming.registration.as_deref() {
                match storage_conversation(&incoming.conversation, Some(reg)) {
                    Ok(storage) => incoming.conversation = storage,
                    Err(error) => {
                        return KeyedOutcome::DeadLetter {
                            failure: error.to_string(),
                        };
                    }
                }
            }

            // Strict fail-closed boundary (`visitor-assistance`, `UC-VA1`–`UC-VA6`):
            // connectors declaring `admit: public_visitors` (and verification
            // triggers) NEVER enter member admission, `state/instrukt.db`
            // conversation bindings, or unjailed `company-agent` sessions.
            let initial_admitted = self.current.get();
            let is_public_visitor = visitor_trigger.is_some()
                || self
                    .connector_policy(&initial_admitted, &company, &incoming.connector)
                    .is_some_and(|(_, admit, _)| admit == ConnectorAdmit::PublicVisitors);
            if is_public_visitor {
                if incoming.edit.is_some() {
                    return KeyedOutcome::Ack;
                }
                if !self
                    .wait_for_ready(&company, &incoming.connector, &mut shutdown)
                    .await
                {
                    return KeyedOutcome::Interrupted;
                }
                let admitted_gen = self.current.get();
                let Some(admitted_company) = admitted_gen.company(&company) else {
                    return KeyedOutcome::Ack;
                };
                if !self
                    .connector_policy(&admitted_gen, &company, &incoming.connector)
                    .is_some_and(|(_, admit, _)| admit == ConnectorAdmit::PublicVisitors)
                {
                    // Never allow a message queued for public visitors to cross
                    // over into member handling if config changed in flight.
                    return KeyedOutcome::Ack;
                }
                let validated = match self.validate_incoming(&admitted_gen, &company, &incoming) {
                    Ok(validated) => validated,
                    Err(error) => {
                        return KeyedOutcome::DeadLetter {
                            failure: error.to_string(),
                        };
                    }
                };
                incoming.conversation = validated.storage_conversation.clone();
                return match process_public_visitor_message(PublicVisitorContext {
                    home: &self.home,
                    env: &self.env,
                    admitted: &admitted_gen,
                    company: admitted_company,
                    connectors: self.connectors.as_ref(),
                    transcriber: self.transcriber.as_ref(),
                    deps: &self.visitor_deps,
                    validated: &validated,
                    incoming: &incoming,
                    trigger: visitor_trigger.as_ref(),
                    now: self.now(),
                })
                .await
                {
                    Ok(()) => KeyedOutcome::Ack,
                    Err(error) => {
                        tracing::warn!(
                            target: LOG_TARGET,
                            event = "public_visitor_delivery_retry",
                            company = %company,
                            connector = %incoming.connector,
                            error = %error,
                            "public visitor delivery failed transiently"
                        );
                        KeyedOutcome::RetryAfter {
                            delay: RETRY_POLL,
                            scheduled_at: self.now(),
                        }
                    }
                };
            }

            let state = RunnerState::new(&self.home);
            let tentative_key = TurnKey {
                company: &company,
                connector: &incoming.connector,
                conversation: &incoming.conversation,
                message: &incoming.message,
            };
            let existing = match load_turn(&state, &tentative_key) {
                Ok(turn) => turn,
                Err(error) => {
                    tracing::warn!(target: LOG_TARGET, event = "conversation_turn_load_failed", %error);
                    return KeyedOutcome::Interrupted;
                }
            };
            if self.nothing_left_to_do(&tentative_key, &incoming, existing.as_ref()) {
                return KeyedOutcome::Ack;
            }
            if !self
                .wait_for_ready(&company, &incoming.connector, &mut shutdown)
                .await
            {
                return KeyedOutcome::Interrupted;
            }
            let validated = match self.validate_incoming(&self.current.get(), &company, &incoming) {
                Ok(validated) => validated,
                Err(error) => {
                    self.clear_ephemeral(&tentative_key);
                    return KeyedOutcome::DeadLetter {
                        failure: error.to_string(),
                    };
                }
            };
            let normalized_changed = incoming.conversation != validated.storage_conversation;
            incoming.conversation = validated.storage_conversation.clone();
            let k = TurnKey {
                company: &company,
                connector: &incoming.connector,
                conversation: &incoming.conversation,
                message: &incoming.message,
            };
            let existing = if normalized_changed {
                match load_turn(&state, &k) {
                    Ok(turn) => turn,
                    Err(error) => {
                        tracing::warn!(target: LOG_TARGET, event = "conversation_turn_load_failed", %error);
                        return KeyedOutcome::Interrupted;
                    }
                }
            } else {
                existing
            };
            if self.nothing_left_to_do(&k, &incoming, existing.as_ref()) {
                return KeyedOutcome::Ack;
            }
            match _edit::course(incoming.edit, existing.as_ref()) {
                _edit::Course::Correct => {
                    return self
                        .reply_to_accepted_edit(&k, &incoming, &mut shutdown)
                        .await;
                }
                _edit::Course::Claim(edit) => {
                    if let Err(error) = claim_edit(
                        &state,
                        &k,
                        &incoming.sender,
                        incoming.is_direct,
                        edit.at,
                        self.now(),
                    ) {
                        tracing::warn!(target: LOG_TARGET, event = "conversation_edit_unclaimed", %error);
                        return KeyedOutcome::Interrupted;
                    }
                }
                _edit::Course::Deliver | _edit::Course::Done => {}
            }

            let admitted_sender = if let Some(ref turn) = existing
                && turn.attempt_status == AttemptStatus::Dispatched
                && let Some(name) = turn.sender_name.clone()
            {
                if turn.replied_at.is_some() {
                    self.clear_ephemeral(&k);
                } else {
                    self.ephemeral.register_admitted_with_context(
                        &k,
                        &incoming.sender,
                        validated.request_context(),
                        turn.updated_at,
                    );
                }
                AdmittedSender {
                    sender: Sender {
                        name,
                        email: turn.sender_email.clone(),
                        is_admin: turn.sender_is_admin,
                    },
                    voice_display_name: None,
                }
            } else {
                match self.admit_sender(&k, &incoming, &mut shutdown).await {
                    AdmitOutcome::Admitted(admitted) => {
                        let undelivered =
                            existing.as_ref().is_none_or(|turn| turn.boundary.is_none());
                        if let Some(edit) = incoming.edit
                            && undelivered
                        {
                            match self
                                .latest_when_edited(&k, &incoming, edit, &mut shutdown)
                                .await
                            {
                                Ok(true) => {}
                                Ok(false) => {
                                    return self.decline_edit(&k, &incoming, &mut shutdown).await;
                                }
                                Err(outcome) => return outcome,
                            }
                        }
                        self.ephemeral.register_admitted_with_context(
                            &k,
                            &incoming.sender,
                            validated.request_context(),
                            self.now(),
                        );
                        admitted
                    }
                    AdmitOutcome::Refused => return KeyedOutcome::Ack,
                    AdmitOutcome::Invalid(failure) => return KeyedOutcome::DeadLetter { failure },
                    AdmitOutcome::Interrupted => return KeyedOutcome::Interrupted,
                }
            };

            loop {
                let binding = match self
                    .dispatch_or_reattach(&delivery, &k, &incoming, &admitted_sender, &mut shutdown)
                    .await
                {
                    DispatchLoopOutcome::Attached(binding) => binding,
                    DispatchLoopOutcome::AlreadySettled => {
                        self.clear_ephemeral(&k);
                        return KeyedOutcome::Ack;
                    }
                    DispatchLoopOutcome::Finish(outcome) => return outcome,
                    DispatchLoopOutcome::Interrupted => return KeyedOutcome::Interrupted,
                };
                match self
                    .observe_until_exit(&delivery, binding, &incoming, &mut shutdown)
                    .await
                {
                    ObserveOutcome::Finish(outcome) => return outcome,
                    ObserveOutcome::Redispatch => continue,
                }
            }
        })
    }

    fn on_exhausted(&self, payload: &[u8], failure: &str) {
        let (Ok(wire), state) = (
            serde_json::from_slice::<InboundConversationMessage>(payload),
            RunnerState::new(&self.home),
        ) else {
            return;
        };
        let Ok(company) = ProjectSlug::parse(&wire.company) else {
            return;
        };
        let admitted = self.current.get();
        if wire.visitor_trigger.is_some()
            || self
                .connector_policy(&admitted, &company, &wire.incoming.connector)
                .is_some_and(|(_, admit, _)| admit == ConnectorAdmit::PublicVisitors)
        {
            // Public visitor traffic never touches `state/instrukt.db`
            // member conversation bindings or member dead-letter settlement.
            return;
        }
        let mut incoming = wire.incoming;
        if let Some(reg) = incoming.registration.as_deref()
            && let Ok(storage) = storage_conversation(&incoming.conversation, Some(reg))
        {
            incoming.conversation = storage;
        }
        let k = TurnKey {
            company: &company,
            connector: &incoming.connector,
            conversation: &incoming.conversation,
            message: &incoming.message,
        };
        let turn = load_turn(&state, &k).ok().flatten();
        if matches!(
            _edit::course(incoming.edit, turn.as_ref()),
            _edit::Course::Done | _edit::Course::Correct
        ) {
            return;
        }
        let reference = format!(
            "{company}:{}:{}",
            incoming.connector,
            provider_conversation(&incoming.conversation)
        );
        let (admitted, now) = (self.current.get(), self.now());
        let post_err = self
            .validate_incoming(&admitted, k.company, &incoming)
            .and_then(|validated| {
                let connector = self
                    .connectors
                    .open(&admitted, k.company, k.connector)
                    .map_err(ConversationError::from)?;
                let parts = split(STANDARD_ERROR_REPLY, connector.limits().message_chars);
                post_direct_pieces(
                    connector.as_ref(),
                    &validated.provider_conversation,
                    &parts,
                    None,
                    validated.request_context(),
                    now,
                )
            })
            .err();
        let _ = self
            .finish_terminal_settlement(&admitted, &k, &incoming, &reference, failure, post_err);
    }
}

struct CachedCapture {
    admitted: Arc<Admitted>,
    receiver: Option<SessionRef>,
    captured: Captured,
}

pub(super) struct CachedAttachments {
    admitted: Arc<Admitted>,
    effective: Vec<instrukt_connector::Attachment>,
    prepared: Arc<[PreparedAttachment]>,
}

struct AdmittedSender {
    sender: Sender,
    voice_display_name: Option<String>,
}

enum AdmitOutcome {
    Admitted(AdmittedSender),
    Refused,
    Invalid(String),
    Interrupted,
}

enum CaptureOutcome {
    Captured(Captured),
    Invalid(String),
    Interrupted,
}

struct ReattachArgs<'a> {
    delivery: &'a KeyedDelivery,
    state: &'a RunnerState,
    admitted_gen: &'a Arc<Admitted>,
    adapter: &'a Arc<dyn RuntimeAdapter>,
    binding: &'a Conversation,
    turn: &'a TurnRecord,
    key: &'a TurnKey<'a>,
    incoming: &'a Incoming,
    sender: &'a Sender,
}

enum AdmitDecision {
    Admitted(Sender),
    Refused(RefusalReason),
    Waiting(ConnectorError),
}

enum DispatchLoopOutcome {
    Attached(Conversation),
    AlreadySettled,
    Finish(KeyedOutcome),
    Interrupted,
}

enum ReattachDecision {
    Attached(Conversation),
    RetryLoop,
    Finish(KeyedOutcome),
    Interrupted,
}

enum ObserveOutcome {
    Finish(KeyedOutcome),
    Redispatch,
}

fn classify_admission(admission: Admission, admit: ConnectorAdmit) -> AdmitDecision {
    match admission {
        Admission::Admitted(sender) if admit == ConnectorAdmit::AdminsOnly && !sender.is_admin => {
            AdmitDecision::Refused(RefusalReason::NotAdmin)
        }
        Admission::Admitted(sender) => AdmitDecision::Admitted(sender),
        Admission::NotOwn => AdmitDecision::Refused(match admit {
            ConnectorAdmit::Members | ConnectorAdmit::PublicVisitors => RefusalReason::NotOwn,
            ConnectorAdmit::AdminsOnly => RefusalReason::NotAdmin,
        }),
        Admission::Undecided { cause, wait } => {
            AdmitDecision::Waiting(ConnectorError { cause, wait })
        }
    }
}

fn wait_until(wait: Option<&Wait>) -> Instant {
    wait.map_or_else(|| Instant::now() + RETRY_POLL, Wait::until)
}

async fn sleep_or_stop(until: Instant, shutdown: &mut watch::Receiver<bool>) -> bool {
    if *shutdown.borrow() {
        return true;
    }
    tokio::select! {
        biased;
        res = shutdown.changed() => res.is_err() || *shutdown.borrow(),
        () = tokio::time::sleep_until(until.into()) => *shutdown.borrow(),
    }
}
