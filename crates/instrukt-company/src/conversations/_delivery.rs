//! Framing, procedure lookup, runtime dispatch, rollover, and native
//! succession helpers for keyed company conversation delivery.
use std::path::PathBuf;

use instrukt_connector::{ConversationDisplay, Incoming, Sender};
use instrukt_core::config::{Admitted, AgentSelection, Agents, COMPANY_AGENT_ROLE};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, RunId, SessionRef, SnippetId};
use instrukt_core::index::{GlobalIndex, IndexEntry, RoleProcedure};
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::keyed::{self, RuntimeInvocation};
use instrukt_runner::runtime::{
    DispatchError, FollowupAssignment, Presence, RuntimeAdapter, RuntimeAssignment, RuntimeError,
    RuntimeStart, SelectionOperation, Thread, TurnFile,
};
use instrukt_runner::sessions::SessionsError;
use instrukt_runner::state::{self, RunnerState};
use jiff::{SignedDuration, Timestamp};

use super::_attachments::PreparedAttachment;
use super::_binding::provider_conversation;
use super::_channel::ChannelContext;
use super::_channel_store::{Offer, given};
use super::_cold_history::packet_for;
use super::_context::{Captured, effective_attachments};
use super::_delivery_identity::addressed_input_id;
use super::_envelopes::{FramedInput, framed};
use super::_intake::{conversation_title, default_binding_title};
use super::_scope::BindingScope;
use super::_store::{
    Conversation, DispatchedTurn, TurnKey, clear_rejected_dispatch, lock, record_dispatched,
    record_offer, reread, set_binding_display_title, set_binding_failure, set_binding_request,
    set_binding_session, set_dispatch_command_id, set_turn_failure,
};
use super::{ConversationError, LOG_TARGET, envelopes};

/// Initial backoff delay before retrying a failed addressed turn.
pub const FAILED_RETRY_DELAY: SignedDuration = SignedDuration::from_mins(2);
/// Maximum backoff delay between failed-turn retries.
pub const FAILED_RETRY_LIMIT: SignedDuration = SignedDuration::from_mins(15);
/// Maximum retries after the initial failed addressed turn.
pub const FAILED_RETRY_MAX_ATTEMPTS: u32 = 3;

/// Maximum wait for the runtime dispatch lock.
pub(super) const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

pub(super) fn retry_delay(previous_failures: u32) -> std::time::Duration {
    let signed = (FAILED_RETRY_DELAY * (1_i32 << previous_failures.min(3))).min(FAILED_RETRY_LIMIT);
    std::time::Duration::from_secs(signed.as_secs().max(0) as u64)
}

/// The procedure a conversation's session starts from: the delivered
/// procedure declaring the role. A pending one, like none at all, leaves the
/// conversation without one, and its first message waits.
pub(super) fn opening_procedure<'a>(
    role: &str,
    declared: Option<RoleProcedure<'a>>,
) -> Result<&'a IndexEntry, ConversationError> {
    match declared {
        Some(RoleProcedure::Delivered(entry)) => Ok(entry),
        Some(RoleProcedure::Pending(_)) | None => Err(ConversationError::NoProcedure {
            role: role.to_owned(),
        }),
    }
}

/// Resolve the opening procedure for a connector's `role`: first any delivered
/// published procedure declaring `role`; if `role` is configured in
/// `agents.yaml` without a dedicated procedure of its own, fall back to the
/// delivered `company-agent` procedure.
pub(super) fn opening_procedure_for_role<'a>(
    index: &'a GlobalIndex,
    role: &RoleName,
    agents: &Agents,
) -> Result<&'a IndexEntry, ConversationError> {
    if let Ok(entry) = opening_procedure(
        role.as_str(),
        index.procedures_declaring(role).into_iter().next(),
    ) {
        return Ok(entry);
    }
    if role.as_str() != COMPANY_AGENT_ROLE && agents.roles.contains_key(role.as_str()) {
        let fallback_role = RoleName::parse(COMPANY_AGENT_ROLE)
            .map_err(|e| ConversationError::Refused(e.to_string()))?;
        return opening_procedure(
            COMPANY_AGENT_ROLE,
            index
                .procedures_declaring(&fallback_role)
                .into_iter()
                .next(),
        );
    }
    Err(ConversationError::NoProcedure {
        role: role.to_string(),
    })
}

/// The runner-authored opening assignment of a conversation session.
pub(super) fn assignment(
    admitted: &Admitted,
    c: &Conversation,
    procedure: &SnippetId,
) -> Result<String, ConversationError> {
    let role = c.role.as_str();
    let capabilities = admitted
        .agents()
        .capabilities(role)?
        .describe_for_assignment();
    let scope_line = match c.session_scope {
        BindingScope::Conversation => {
            format!("Conversation: {}", provider_conversation(&c.conversation))
        }
        BindingScope::Channel => format!(
            "Session scope: channel (the one agent of channel {}, for all its threads)",
            provider_conversation(&c.conversation)
        ),
        BindingScope::Company => {
            "Session scope: company (shared across admitted conversations on this connector)"
                .to_owned()
        }
    };
    let reply_line = match c.session_scope {
        BindingScope::Channel => {
            "\nReply mode: explicit (raw turn output is not posted; `instrukt company reply --text <text>` answers under the message that calls you, or at the top level of the channel when none does; `--conversation <id>` answers in another thread of the channel; optionally publish short active-turn progress with `instrukt company status --text <text>`)"
        }
        BindingScope::Conversation => {
            "\nReply mode: explicit (raw turn output is not posted; send replies to members with `instrukt company reply --text <text>`, and optionally publish short active-turn progress with `instrukt company status --text <text>`)"
        }
        BindingScope::Company => {
            "\nReply mode: explicit (raw turn output is not posted; send replies to members with `instrukt company reply --conversation <id> --text <text>`, and optionally publish short active-turn progress with `instrukt company status --conversation <id> --text <text>`)"
        }
    };
    Ok(instrukt_runner::control::Control::Assignment.frame(&format!(
        "instrukt conversation assignment\nProcedure: {procedure}\nRole: {role}\n{capabilities}\nCompany: {}\nConnector: {}\n{scope_line}{reply_line}\nLoad `instrukt docs get {procedure} --closure` before handling the member's message.\n",
        c.company, c.connector
    )))
}

/// Framed delivery payload and its deterministic verification metadata.
pub(super) struct FramedDelivery {
    pub boundary: String,
    pub content: String,
    pub packet_ref: Option<String>,
    pub command_id: String,
    /// What changed for the agent of its channel, when it has one.
    pub channel: Option<ChannelContext>,
}

impl FramedDelivery {
    /// What the message gives the agent of its channel.
    fn gives(&self) -> Option<&str> {
        self.channel.as_ref().map(|context| context.given.as_str())
    }
}

/// Frame an addressed message with its freshly captured context, update the
/// binding's display title, and mint the deterministic command identity and
/// masked packet reference.
pub(super) fn frame_delivery(
    state: &RunnerState,
    c: &Conversation,
    incoming: &Incoming,
    sender: &Sender,
    captured: &Captured,
    attachments: &[PreparedAttachment],
) -> Result<FramedDelivery, ConversationError> {
    let display_conversation = provider_conversation(&incoming.conversation);
    let (boundary, base_content) = framed(&FramedInput {
        connector: &c.connector,
        conversation: display_conversation,
        sender: &sender.name,
        sender_email: sender.email.as_deref(),
        is_admin: sender.is_admin,
        is_direct: incoming.is_direct,
        message: &incoming.message,
        written_at: incoming.written_at,
        text: &captured.text,
        attachments,
        accompanying: &captured.accompanying,
        channel: captured.channel.as_ref(),
    })?;
    let display_label = captured.display.as_ref().map(|display| match display {
        ConversationDisplay::Channel(channel) => format!("#{channel}"),
        ConversationDisplay::Direct(name) => format!("DM with {name}"),
    });
    let fallback = captured.fallback_label.as_deref();
    let effective = effective_attachments(captured, incoming);
    let title = match (c.session_scope, &display_label) {
        (BindingScope::Channel, Some(channel)) => channel.clone(),
        _ => conversation_title(
            captured.display.as_ref(),
            fallback,
            &captured.text,
            effective,
        ),
    };
    let default_title = conversation_title(None, fallback, "", &[]);
    set_binding_display_title(state, c, &title, captured.display.is_some(), &default_title)?;

    let content = match c.session_scope {
        BindingScope::Conversation | BindingScope::Channel => base_content,
        BindingScope::Company => {
            let safe_conversation = envelopes::control_field(display_conversation);
            let mut body = format!(
                "Company conversation turn\nConnector: {}\nConversation: {safe_conversation}\nDirect: {}\n",
                envelopes::control_field(&c.connector),
                incoming.is_direct
            );
            if let Some(display) = display_label.as_deref() {
                let place = envelopes::control_field(display);
                if !place.is_empty() {
                    body.push_str(&format!("Context: {place}\n"));
                }
            }
            if let Some(thread) = incoming.thread.as_deref() {
                let thread = envelopes::control_field(thread);
                if !thread.is_empty() {
                    body.push_str(&format!("Thread: {thread}\n"));
                }
            } else if incoming.is_direct {
                body.push_str("Thread: direct-message\n");
            }
            body.push_str(&format!(
                "Speaker ID: {}\n",
                envelopes::control_field(&incoming.sender)
            ));
            if let Some(email) = sender
                .email
                .as_deref()
                .filter(|email| !email.trim().is_empty())
            {
                body.push_str(&format!(
                    "Speaker Email: {}\n",
                    envelopes::control_field(email)
                ));
            }
            body.push_str(&format!("Speaker Admin: {}\n", sender.is_admin));
            body.push_str(&format!(
                "Speaker Name: {}\n",
                envelopes::control_field(&sender.name)
            ));
            body.push_str(&format!(
                "Reply command: instrukt company reply --conversation {safe_conversation} --text <text>\n"
            ));
            let header = instrukt_runner::control::Control::Notification.frame(&body);
            format!("{header}\n{base_content}")
        }
    };
    let packet_ref = packet_for(&content, &boundary);
    let command_id = addressed_input_id(
        &c.semantic_key,
        &incoming.conversation,
        &incoming.message,
        &boundary,
    )?;
    Ok(FramedDelivery {
        boundary,
        content,
        packet_ref,
        command_id,
        channel: captured.channel.clone(),
    })
}

pub(super) fn presence_finding_text(
    home: &Home,
    adapter: &dyn RuntimeAdapter,
    semantic_key: &str,
    session: &SessionRef,
    presence: Presence,
) -> String {
    keyed::presence_finding(home, adapter, semantic_key, session, presence)
        .ok()
        .flatten()
        .map_or_else(
            || {
                format!(
                    "the runtime cannot establish presence for thread {session} under `{semantic_key}`"
                )
            },
            |finding| finding.to_string(),
        )
}

/// Safe operator diagnostic for a delivery error (never leaking raw native output).
pub(super) fn diagnostic_for(adapter: &dyn RuntimeAdapter, error: &ConversationError) -> String {
    match error {
        ConversationError::Runtime(native) => adapter
            .diagnostic("conversation delivery", native)
            .to_string(),
        ConversationError::Sessions(SessionsError::Runtime(native)) => adapter
            .diagnostic("conversation delivery", native)
            .to_string(),
        other => other.to_string(),
    }
}

pub(super) fn is_rejected_send(
    adapter: &dyn RuntimeAdapter,
    session: &SessionRef,
    error: &ConversationError,
) -> bool {
    match error {
        ConversationError::Runtime(err)
        | ConversationError::Sessions(SessionsError::Runtime(err)) => {
            matches!(err, RuntimeError::CommandPreviouslyRejected { .. })
                || adapter.send_certainly_rejected(session, err)
        }
        _ => false,
    }
}

pub(super) fn is_misplaced_idle(error: &ConversationError) -> bool {
    matches!(
        error,
        ConversationError::Sessions(SessionsError::ThreadMisplaced { idle: true, .. })
            | ConversationError::Runtime(RuntimeError::ThreadMisplaced { idle: true, .. })
    )
}

fn display_title_for(state: &RunnerState, c: &Conversation) -> Result<String, ConversationError> {
    Ok(state
        .read(|conn, path| {
            conn.query_row(
                "SELECT display_title FROM connected_conversations
                 WHERE company=?1 AND connector=?2 AND conversation=?3",
                params![c.company.as_str(), c.connector, c.conversation],
                |row| row.get::<_, Option<String>>(0),
            )
            .map_err(state::sql(path))
        })?
        .flatten()
        .unwrap_or_else(|| default_binding_title(c.session_scope, &c.connector)))
}

/// Shared inputs for starting or sending a conversation turn.
pub(super) struct DeliveryContext<'a> {
    pub home: &'a Home,
    pub admitted: &'a Admitted,
    pub adapter: &'a dyn RuntimeAdapter,
    pub binding: &'a Conversation,
    pub incoming: &'a Incoming,
    pub sender: &'a Sender,
    pub framed: &'a FramedDelivery,
    pub turn_files: &'a [TurnFile],
    pub now: Timestamp,
    pub session_attribution: Option<&'a dyn instrukt_runner::interfaces::SessionAttribution>,
}

pub(super) fn role_choices(
    admitted: &Admitted,
    company: &ProjectSlug,
    role: &RoleName,
) -> Result<Vec<AgentSelection>, ConversationError> {
    let config = &admitted
        .company(company)
        .ok_or_else(|| ConversationError::Refused(format!("company {company} is not admitted")))?
        .config;
    Ok(admitted
        .agents()
        .select(Some(role.as_str()), config.profiles()?.as_deref())?)
}

/// Continues `run`, the last one of conversation `c`, on what its role starts
/// on now, when it ended on its quota; `None` for a run that ended otherwise.
/// What the binding records of the selection follows with the event of that
/// account (`instrukt_runner::reselection`).
pub(super) fn continue_on_next_choice(
    home: &Home,
    admitted: &Admitted,
    adapter: &dyn RuntimeAdapter,
    c: &Conversation,
    thread: &Thread,
    run: &RunId,
    now: Timestamp,
) -> Result<Option<AgentSelection>, ConversationError> {
    let session = &thread.session;
    let ended = instrukt_runner::agents::observe_capacity(home, adapter, session, now)?;
    let Some(ended) = ended.filter(|ended| ended.run == run.as_str()) else {
        return Ok(None);
    };
    adapter.verify_thread_project(&home.company_dir(&c.company), thread, Some(&c.semantic_key))?;
    let selection = instrukt_runner::agents::select(
        home,
        &role_choices(admitted, &c.company, &c.role)?,
        adapter.last_snapshot().as_ref().map(|s| &s.snapshot),
        now,
    )?;
    adapter.continue_run(session, &ended.run, &selection)?;
    Ok(Some(selection))
}

/// Start a brand-new keyed conversation session for `incoming` (the opening
/// turn of binding `c`). Persists `conversation_turns` with `attempt_status =
/// 'dispatched'` before runtime I/O and backfills `dispatch_command_id` and
/// `connected_conversations.session` once `keyed::start` returns.
pub(super) fn start_conversation_session(
    ctx: &DeliveryContext<'_>,
) -> Result<(SessionRef, Option<String>), ConversationError> {
    let DeliveryContext {
        home,
        admitted,
        adapter,
        binding: c,
        incoming,
        sender,
        framed,
        turn_files,
        now,
        session_attribution,
    } = *ctx;
    let state = RunnerState::new(home);
    let invocation = RuntimeInvocation::acquire(home, LOCK_WAIT)?;
    let choices = role_choices(admitted, &c.company, &c.role)?;
    // A session that is started again opens with what it was first asked.
    let gives = framed.gives().filter(|_| c.request.is_none());
    let mut request = match &c.request {
        Some(raw) => serde_json::from_str::<RuntimeStart>(raw)?,
        None => {
            let index = GlobalIndex::load_readable(home)?.unwrap_or_default();
            let procedure = opening_procedure_for_role(&index, &c.role, admitted.agents())?
                .id
                .clone();
            let checkout: PathBuf = home.company_dir(&c.company);
            let selection = Some(instrukt_runner::agents::select(
                home,
                &choices,
                adapter.last_snapshot().as_ref().map(|s| &s.snapshot),
                now,
            )?);
            let brief = format!(
                "{}\n{}",
                assignment(admitted, c, &procedure)?,
                framed.content
            );
            let request = RuntimeStart {
                place: None,
                selection,
                selection_evidence: Some(
                    adapter.selection_realization(SelectionOperation::ThreadStart),
                ),
                checkout,
                title: display_title_for(&state, c)?,
                key: c.semantic_key.clone(),
                brief,
                worktree: None,
                launch_modes: None,
                native_launch: None,
                candidates: None,
            };
            let request_json = serde_json::to_string(&request)?;
            set_binding_request(
                &state,
                c,
                &incoming.conversation,
                &incoming.message,
                &request_json,
            )?;
            request
        }
    };

    request.candidates = Some(choices);
    let packet_ref =
        packet_for(&request.brief, &framed.boundary).or_else(|| framed.packet_ref.clone());
    let turn_key = TurnKey {
        company: &c.company,
        connector: &c.connector,
        conversation: &incoming.conversation,
        message: &incoming.message,
    };
    record_dispatched(
        &state,
        &DispatchedTurn {
            key: turn_key.clone(),
            sender: &incoming.sender,
            sender_name: &sender.name,
            sender_email: sender.email.as_deref(),
            sender_is_admin: sender.is_admin,
            is_direct: incoming.is_direct,
            dispatch_command_id: None,
            boundary: &framed.boundary,
            packet_ref: packet_ref.as_deref(),
            reply_reference: incoming.reply_reference.as_deref(),
            channel: c.channel(),
            gives,
            now,
        },
    )?;

    let keyed::Launch { thread, selection } = keyed::start(
        adapter,
        &RuntimeAssignment {
            bindings: None,
            invocation: &invocation,
            project: None,
            request: &request,
            existing_worktree: None,
            turn_files,
            now,
        },
    )?;
    let start_cmd = keyed::start_command_id(&state, adapter.runtime_name(), &c.semantic_key)?;
    if let Some(cmd_id) = start_cmd.as_deref() {
        set_dispatch_command_id(&state, &turn_key, cmd_id, now)?;
    }
    set_binding_session(&state, c, &thread.session)?;
    instrukt_runner::interfaces::record_session_attribution(
        session_attribution,
        home,
        thread.session.clone(),
        c.role.clone(),
        selection.as_ref(),
        instrukt_runner::interfaces::AttributionScope::Company(c.company.clone()),
        now,
    );
    tracing::info!(
        target: LOG_TARGET,
        event = "conversation_session_started",
        company = %c.company,
        connector = %c.connector,
        key = %c.semantic_key,
        session = %thread.session
    );
    Ok((thread.session, start_cmd))
}

/// Send an addressed turn to an already-bound conversation session using its
/// deterministic idempotent `command_id`. Persists `conversation_turns` with
/// `attempt_status = 'dispatched'` strictly before `dispatch_send` only once
/// thread presence and project placement verify cleanly.
pub(super) fn send_to_bound_session(
    ctx: &DeliveryContext<'_>,
    session: &SessionRef,
) -> Result<(), ConversationError> {
    let DeliveryContext {
        home,
        adapter,
        binding: c,
        incoming,
        sender,
        framed,
        turn_files,
        now,
        ..
    } = *ctx;
    let state = RunnerState::new(home);
    let invocation = RuntimeInvocation::acquire(home, LOCK_WAIT)?;
    let _key_guard = keyed::KeyGuard::claim(&invocation, adapter, &c.semantic_key, None, now)?;
    let thread = adapter.read_state(session)?;
    if thread.presence() != Presence::Present {
        return Err(SessionsError::Gone(session.clone()).into());
    }
    adapter.verify_thread_project(
        &home.company_dir(&c.company),
        &thread,
        Some(&c.semantic_key),
    )?;

    let turn_key = TurnKey {
        company: &c.company,
        connector: &c.connector,
        conversation: &incoming.conversation,
        message: &incoming.message,
    };
    let mut marked = false;
    let result = adapter.dispatch_send(
        session,
        &framed.command_id,
        &framed.content,
        turn_files,
        &mut || {
            record_dispatched(
                &state,
                &DispatchedTurn {
                    key: turn_key.clone(),
                    sender: &incoming.sender,
                    sender_name: &sender.name,
                    sender_email: sender.email.as_deref(),
                    sender_is_admin: sender.is_admin,
                    is_direct: incoming.is_direct,
                    dispatch_command_id: Some(&framed.command_id),
                    boundary: &framed.boundary,
                    packet_ref: framed.packet_ref.as_deref(),
                    reply_reference: incoming.reply_reference.as_deref(),
                    channel: c.channel(),
                    gives: framed.gives(),
                    now,
                },
            )
            .map_err(|err| RuntimeError::Refused(err.to_string()))?;
            marked = true;
            Ok(())
        },
    );
    match result {
        Ok(()) => Ok(()),
        Err(DispatchError::BeforeWrite(error) | DispatchError::BeforeFrame(error)) => {
            if marked {
                let _ = clear_rejected_dispatch(&state, &turn_key, None, now);
            }
            Err(error.into())
        }
        Err(DispatchError::AfterFrame(error)) => {
            let conv_err: ConversationError = error.into();
            if is_rejected_send(adapter, session, &conv_err) {
                clear_rejected_dispatch(&state, &turn_key, None, now)?;
            }
            Err(conv_err)
        }
    }
}

/// Inputs for idempotently replaying a previously dispatched conversation turn.
pub(super) struct ReplaySend<'a> {
    pub home: &'a Home,
    pub adapter: &'a dyn RuntimeAdapter,
    pub binding: &'a Conversation,
    pub session: &'a SessionRef,
    pub command_id: &'a str,
    /// The message that is sent again, and what it gives the agent of its
    /// channel now.
    pub message: TurnKey<'a>,
    pub gives: Option<&'a str>,
    pub content: &'a str,
    pub turn_files: &'a [TurnFile],
    pub now: Timestamp,
}

/// Replay a previously persisted `dispatch_command_id` idempotently when
/// recovering an already-dispatched turn whose frame was not observed running.
pub(super) fn replay_dispatched_send(replay: &ReplaySend<'_>) -> Result<(), ConversationError> {
    let ReplaySend {
        home,
        adapter,
        binding: c,
        session,
        command_id,
        ref message,
        gives,
        content,
        turn_files,
        now,
    } = *replay;
    let invocation = RuntimeInvocation::acquire(home, LOCK_WAIT)?;
    let _key_guard = keyed::KeyGuard::claim(&invocation, adapter, &c.semantic_key, None, now)?;
    let thread = adapter.read_state(session)?;
    if thread.presence() != Presence::Present {
        return Err(SessionsError::Gone(session.clone()).into());
    }
    adapter.verify_thread_project(
        &home.company_dir(&c.company),
        &thread,
        Some(&c.semantic_key),
    )?;
    let state = RunnerState::new(home);
    let mut offer = || match c.channel().zip(gives) {
        Some((channel, given)) => record_offer(&state, message, Offer { channel, given })
            .map_err(|err| RuntimeError::Refused(err.to_string())),
        None => Ok(()),
    };
    match adapter.dispatch_send(session, command_id, content, turn_files, &mut offer) {
        Ok(()) => Ok(()),
        Err(
            DispatchError::BeforeWrite(error)
            | DispatchError::BeforeFrame(error)
            | DispatchError::AfterFrame(error),
        ) => Err(error.into()),
    }
}

/// Adopt a ready replacement binding recorded in `runtime_bindings` /
/// `runtime_generations`, or return `Some(pending)` when a successor is still
/// being prepared.
pub(super) fn adopt_replacement(
    home: &Home,
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    c: &mut Conversation,
) -> Result<Option<SessionRef>, ConversationError> {
    let Some(current) = &c.session else {
        return Ok(None);
    };
    if let Some((successor, ready)) =
        keyed::replacement_binding(home, adapter, &c.semantic_key, current)?
    {
        if !ready {
            return Ok(Some(successor));
        }
        set_binding_session(state, c, &successor)?;
        c.session = Some(successor);
    }
    Ok(None)
}

/// Create and adopt a successor session for an archived, absent, or misplaced
/// conversation binding (`UC-CV20`).
pub(super) fn execute_succeed(
    home: &Home,
    admitted: &Admitted,
    adapter: &dyn RuntimeAdapter,
    state: &RunnerState,
    c: &Conversation,
    now: Timestamp,
    session_attribution: Option<&dyn instrukt_runner::interfaces::SessionAttribution>,
) -> Result<(), ConversationError> {
    let invocation = RuntimeInvocation::acquire(home, LOCK_WAIT)?;
    let mut request = match c.request.as_deref() {
        Some(raw) => serde_json::from_str::<RuntimeStart>(raw)?,
        None => keyed::request(home, adapter, &c.semantic_key)?,
    };
    let original = request.clone();
    request.candidates = Some(role_choices(admitted, &c.company, &c.role)?);
    request.title = display_title_for(state, c)?;
    let session = c.session.as_ref().ok_or_else(|| {
        ConversationError::Refused("successor has no owner-retained native ID".into())
    })?;
    let keyed::Launch { thread, selection } = keyed::succeed(
        adapter,
        &FollowupAssignment {
            bindings: None,
            original_request: Some(&original),
            invocation: &invocation,
            request: &request,
            session,
            worktree_path: None,
            project: None,
            now,
        },
    )?;
    instrukt_runner::interfaces::record_session_attribution(
        session_attribution,
        home,
        thread.session,
        c.role.clone(),
        selection.as_ref(),
        instrukt_runner::interfaces::AttributionScope::Company(c.company.clone()),
        now,
    );
    Ok(())
}

/// Observed state of a healthy session that is currently unable to accept a new turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HealthyWait {
    pub session: SessionRef,
    pub state: instrukt_runner::runtime::SessionState,
    pub native_status: String,
}

/// Outcome of one synchronous binding-locked dispatch attempt.
pub(super) enum DispatchStep {
    Dispatched {
        binding: Box<Conversation>,
        session: SessionRef,
        command_id: Option<String>,
    },
    /// The effective receiving session, or what it was given of its channel,
    /// changed under the binding lock after framing; return to the outer loop to recapture and reframe before sending.
    ReceiverChanged,
    WaitHealthy(Option<HealthyWait>),
    Failed(String),
}

/// Whether an earlier message gave the agent of the channel something after
/// `framed` was compared with what it had.
fn given_since(
    state: &RunnerState,
    c: &Conversation,
    framed: &FramedDelivery,
) -> Result<bool, ConversationError> {
    let Some((channel, context)) = c.channel().zip(framed.channel.as_ref()) else {
        return Ok(false);
    };
    let now = given(state, &c.company, &c.connector, channel, c.session.as_ref())?;
    Ok(now.map(|given| given.read_us()) != context.compared_with_us)
}

/// Acquire the binding lock, adopt replacements / succeed / roll over if
/// needed, verify thread presence and project placement, and start or send
/// one addressed turn.
pub(super) fn dispatch_once_blocking(ctx: &DeliveryContext<'_>) -> DispatchStep {
    let DeliveryContext {
        home,
        admitted,
        adapter,
        binding,
        incoming,
        framed,
        now,
        session_attribution,
        ..
    } = *ctx;
    let state = RunnerState::new(home);
    let _guard = match lock(home, binding) {
        Ok(guard) => guard,
        Err(error) => return DispatchStep::Failed(error.to_string()),
    };
    let mut current = match reread(&state, binding) {
        Ok(Some(c)) => c,
        Ok(None) => return DispatchStep::Failed("conversation binding disappeared".into()),
        Err(error) => return DispatchStep::Failed(error.to_string()),
    };
    match adopt_replacement(home, &state, adapter, &mut current) {
        Ok(Some(_pending)) => {
            if let Err(error) = execute_succeed(
                home,
                admitted,
                adapter,
                &state,
                &current,
                now,
                session_attribution,
            ) {
                let cause = diagnostic_for(adapter, &error);
                let _ = set_binding_failure(&state, &current, Some(&cause));
                return DispatchStep::Failed(cause);
            }
            return DispatchStep::WaitHealthy(None);
        }
        Ok(None) => {}
        Err(error) => return DispatchStep::Failed(diagnostic_for(adapter, &error)),
    }
    if current.session != binding.session {
        return DispatchStep::ReceiverChanged;
    }

    let current_ctx = DeliveryContext {
        binding: &current,
        ..*ctx
    };
    if let Some(session) = current.session.clone() {
        let thread = match adapter.read_state(&session) {
            Ok(thread) => thread,
            Err(error) => {
                let cause = adapter
                    .diagnostic("conversation delivery", &error)
                    .to_string();
                return DispatchStep::Failed(cause);
            }
        };
        if thread.presence() != Presence::Present {
            if matches!(thread.presence(), Presence::Archived | Presence::Absent) {
                if let Err(error) = execute_succeed(
                    home,
                    admitted,
                    adapter,
                    &state,
                    &current,
                    now,
                    session_attribution,
                ) {
                    let cause = diagnostic_for(adapter, &error);
                    let _ = set_binding_failure(&state, &current, Some(&cause));
                    return DispatchStep::Failed(cause);
                }
                return DispatchStep::WaitHealthy(None);
            }
            let finding = presence_finding_text(
                home,
                adapter,
                &current.semantic_key,
                &session,
                thread.presence(),
            );
            let _ = set_binding_failure(&state, &current, Some(&finding));
            return DispatchStep::Failed(finding);
        }
        if let Err(error) = adapter.verify_thread_project(
            &home.company_dir(&current.company),
            &thread,
            Some(&current.semantic_key),
        ) {
            let conv_err: ConversationError = error.into();
            if is_misplaced_idle(&conv_err) {
                if let Err(succeed_err) = execute_succeed(
                    home,
                    admitted,
                    adapter,
                    &state,
                    &current,
                    now,
                    session_attribution,
                ) {
                    let cause = diagnostic_for(adapter, &succeed_err);
                    let _ = set_binding_failure(&state, &current, Some(&cause));
                    return DispatchStep::Failed(cause);
                }
                return DispatchStep::WaitHealthy(None);
            }
            return DispatchStep::Failed(diagnostic_for(adapter, &conv_err));
        }
        let is_idle = thread.active_turn().is_none()
            && matches!(
                thread.state(),
                instrukt_runner::runtime::SessionState::Waiting
                    | instrukt_runner::runtime::SessionState::InputReady
                    | instrukt_runner::runtime::SessionState::EndedFailed
            );
        if !is_idle {
            return DispatchStep::WaitHealthy(Some(HealthyWait {
                session,
                state: thread.state(),
                native_status: thread.native_status,
            }));
        }
        match given_since(&state, &current, framed) {
            Ok(false) => {}
            Ok(true) => return DispatchStep::ReceiverChanged,
            Err(error) => return DispatchStep::Failed(error.to_string()),
        }
        match send_to_bound_session(&current_ctx, &session) {
            Ok(()) => {
                let _ = set_binding_failure(&state, &current, None);
                let _ = set_turn_failure(
                    &state,
                    &TurnKey {
                        company: &current.company,
                        connector: &current.connector,
                        conversation: &incoming.conversation,
                        message: &incoming.message,
                    },
                    None,
                    now,
                );
                DispatchStep::Dispatched {
                    binding: Box::new(current),
                    session,
                    command_id: Some(framed.command_id.clone()),
                }
            }
            Err(error) => {
                if is_misplaced_idle(&error) {
                    if let Err(succeed_err) = execute_succeed(
                        home,
                        admitted,
                        adapter,
                        &state,
                        &current,
                        now,
                        session_attribution,
                    ) {
                        let cause = diagnostic_for(adapter, &succeed_err);
                        let _ = set_binding_failure(&state, &current, Some(&cause));
                        return DispatchStep::Failed(cause);
                    }
                    return DispatchStep::WaitHealthy(None);
                }
                DispatchStep::Failed(diagnostic_for(adapter, &error))
            }
        }
    } else {
        match start_conversation_session(&current_ctx) {
            Ok((session, start_cmd)) => {
                let _ = set_binding_failure(&state, &current, None);
                current.session = Some(session.clone());
                DispatchStep::Dispatched {
                    binding: Box::new(current),
                    session,
                    command_id: start_cmd,
                }
            }
            Err(error) => DispatchStep::Failed(diagnostic_for(adapter, &error)),
        }
    }
}
