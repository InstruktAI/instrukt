//! Shared single-entry, command-ID-correlated delivery engine owned by `inputs`
//! for both `InputKind::GitHubMention` and `InputKind::Task` wakes (`F-1`,
//! `task-timing`, `procedure-event-delivery`).

use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoId, TodoSlug};
use instrukt_core::state_db::rusqlite::params;
use jiff::Timestamp;

use crate::events::StalledCause;
use crate::github_mention::MentionPayload;
use crate::inputs::{
    INPUT_WAIT_BOUND, MAX_MESSAGE_BYTES, MentionDeliveryGate, MentionGateOutcome, OVERSIZED,
    accept, digest,
};
use crate::runtime::{Presence, RuntimeAdapter, SendEvidence};
use crate::sessions::{SessionState, SessionsError};
use crate::state::{self, RunnerState, StateError};

/// Fixed assignment metadata retained on `runtime_inputs.assignment` for a
/// single `kind = 'task'` occurrence wake.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct TaskInputMetadata {
    pub project: ProjectSlug,
    pub checkout: std::path::PathBuf,
    pub todo_id: TodoId,
    pub todo: TodoSlug,
    pub key: String,
    pub occurrence: Timestamp,
    pub role: RoleName,
    pub plan_digest: String,
    pub plan_sequence: u64,
    pub workflow_state: String,
}

/// Pre-delivery standing check outcome for a retained `kind = 'task'` entry.
pub(crate) enum TaskGateOutcome {
    Ready,
    Defer { reason: String },
    Obsolete { reason: String },
}

/// Gate invoked outside SQLite locks before crossing the runtime boundary for
/// an unsent or uncertain `kind = 'task'` wake.
pub(crate) trait TaskDeliveryGate: Sync {
    fn check_standing(&self, meta: &TaskInputMetadata) -> TaskGateOutcome;

    fn verify_project(
        &self,
        adapter: &dyn RuntimeAdapter,
        meta: &TaskInputMetadata,
        thread: &crate::runtime::Thread,
    ) -> Result<(), SessionsError>;

    fn on_accepted(
        &self,
        meta: &TaskInputMetadata,
        target: &SessionRef,
        now: Timestamp,
    ) -> Result<(), SessionsError>;

    fn cancel_unsent(&self, meta: &TaskInputMetadata, reason: &str) -> Result<bool, SessionsError>;

    fn on_obstructed(
        &self,
        meta: &TaskInputMetadata,
        target: &SessionRef,
        cause: StalledCause,
        reason: &str,
        now: Timestamp,
    );
}

pub(crate) struct WaitingTaskRow<'a> {
    pub target: &'a SessionRef,
    pub id: &'a str,
    pub content: &'a str,
    pub status: &'a str,
    pub accepted_at: &'a str,
    pub dispatch_command_id: Option<&'a str>,
    pub assignment: Option<&'a str>,
    pub now: Timestamp,
    pub dispatch: bool,
}

pub(crate) struct MentionDispatch<'a> {
    pub target: &'a SessionRef,
    pub input_id: &'a str,
    pub dispatch_command_id: &'a str,
    pub content: &'a str,
    pub payload: &'a MentionPayload,
    pub now: Timestamp,
}

// ---------------------------------------------------------------------
// Shared SQL state transitions for single-entry inputs
// ---------------------------------------------------------------------

pub(crate) fn fail_input(
    state: &RunnerState,
    target: &SessionRef,
    input_id: &str,
    reason: &str,
    only_waiting: bool,
) -> Result<(), StateError> {
    let sql = if only_waiting {
        "UPDATE runtime_inputs SET state='failed',waiting=0,watch_run=0,failure=?4 WHERE runtime=?1 AND session=?2 AND input_id=?3 AND waiting=1"
    } else {
        "UPDATE runtime_inputs SET state='failed',waiting=0,watch_run=0,failure=?4 WHERE runtime=?1 AND session=?2 AND input_id=?3"
    };
    state.write(|tx| {
        tx.execute(
            sql,
            params![
                target.runtime.as_str(),
                target.id.as_str(),
                input_id,
                reason
            ],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        Ok(())
    })
}

pub(crate) fn revert_waiting_to_pending(
    state: &RunnerState,
    target: &SessionRef,
    input_id: &str,
    reason: Option<&str>,
) -> Result<(), StateError> {
    state.write(|tx| {
        tx.execute(
            "UPDATE runtime_inputs SET state='pending',group_id=NULL,waiting=0,selected_content=NULL,dispatch_command_id=NULL,failure=?4 WHERE runtime=?1 AND session=?2 AND input_id=?3 AND waiting=1",
            params![target.runtime.as_str(), target.id.as_str(), input_id, reason],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        Ok(())
    })
}

pub(crate) fn record_pending_defer(
    state: &RunnerState,
    target: &SessionRef,
    input_id: &str,
    reason: &str,
) -> Result<(), StateError> {
    state.write(|tx| {
        tx.execute(
            "UPDATE runtime_inputs SET failure=?4 WHERE runtime=?1 AND session=?2 AND input_id=?3 AND state='pending'",
            params![target.runtime.as_str(), target.id.as_str(), input_id, reason],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        Ok(())
    })
}

pub(crate) fn mark_unconfirmed(
    state: &RunnerState,
    target: &SessionRef,
    group_id: &str,
    reason: &str,
) -> Result<(), StateError> {
    state.write(|tx| {
        tx.execute(
            "UPDATE runtime_inputs SET state='unconfirmed',waiting=0,watch_run=0,failure=?4 WHERE runtime=?1 AND session=?2 AND group_id=?3",
            params![target.runtime.as_str(), target.id.as_str(), group_id, reason],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        Ok(())
    })
}

pub(crate) fn mark_unconfirmed_if_expired(
    state: &RunnerState,
    target: &SessionRef,
    group_id: &str,
    accepted_at: &str,
    now: Timestamp,
) -> Result<bool, SessionsError> {
    let accepted_ts = accepted_at.parse::<Timestamp>().map_err(|error| {
        SessionsError::Refused(format!("invalid input acceptance time: {error}"))
    })?;
    if now.duration_since(accepted_ts) >= INPUT_WAIT_BOUND {
        mark_unconfirmed(
            state,
            target,
            group_id,
            "input consumption unconfirmed after the input wait bound",
        )?;
        Ok(true)
    } else {
        Ok(false)
    }
}

// ---------------------------------------------------------------------
// Shared single-entry command-ID-correlated dispatch engine
// ---------------------------------------------------------------------

pub(crate) struct ReadyMention {
    pub(crate) payload: MentionPayload,
    pub(crate) payload_json: String,
    pub(crate) assignment_json: String,
    pub(crate) framed: String,
    pub(crate) command_id: String,
}

/// Result of preparing a GitHub mention turn across initial pending selection,
/// interrupted-turn replay, and rejected-command rotation, enforcing
/// [`MAX_MESSAGE_BYTES`] identically on every path.
pub(crate) enum PreparedMention {
    Ready(Box<ReadyMention>),
    Oversized { content_digest: String },
    Blocked { reason: String },
    Defer { reason: String },
}

/// Refreshes a mention through `gate`, formats its dual-boundary envelope
/// (rotating away from `previous_framed`'s boundary when present), enforces
/// [`MAX_MESSAGE_BYTES`], and mints a fresh command id.
pub(crate) fn prepare_mention_turn(
    gate: &dyn MentionDeliveryGate,
    payload: &MentionPayload,
    previous_framed: Option<&str>,
    now: Timestamp,
) -> Result<PreparedMention, SessionsError> {
    match gate.prepare(payload, now) {
        MentionGateOutcome::Ready {
            comment_url,
            writers,
            owners_only,
            stripped_body,
        } => {
            let mut updated = payload.clone();
            updated.comment_url = comment_url;
            updated.writers = writers;
            updated.owners_only = owners_only;
            updated.stripped_body = stripped_body;
            let payload_json = serde_json::to_string(&updated)
                .map_err(|e| SessionsError::Refused(e.to_string()))?;
            let assignment_json = serde_json::to_string(&updated.assignment())
                .map_err(|e| SessionsError::Refused(e.to_string()))?;
            let old_boundary = previous_framed.and_then(crate::github_mention::extract_boundary);
            let avoid: Vec<&str> = old_boundary.into_iter().collect();
            let framed = crate::github_mention::format_turn_avoiding(&updated, &avoid)?;
            if framed.len() > MAX_MESSAGE_BYTES {
                return Ok(PreparedMention::Oversized {
                    content_digest: digest(&payload_json),
                });
            }
            let command_id = crate::keyed::request_id()?;
            Ok(PreparedMention::Ready(Box::new(ReadyMention {
                payload: updated,
                payload_json,
                assignment_json,
                framed,
                command_id,
            })))
        }
        MentionGateOutcome::Blocked { reason } => Ok(PreparedMention::Blocked { reason }),
        MentionGateOutcome::Defer { reason } => Ok(PreparedMention::Defer { reason }),
    }
}

enum CommandRejection {
    Rotate {
        new_cmd: String,
        failure: String,
        /// Optional refreshed `(content, assignment, selected_content)` for mentions.
        refreshed: Option<(String, String, String)>,
    },
    SetAside {
        content_digest: String,
    },
    Fail {
        reason: String,
    },
    Defer {
        reason: String,
    },
    LeaveWaiting,
}

trait CommandDeliveryPolicy: Sync {
    fn operation_name(&self) -> &'static str;

    /// Returns `Ok(())` to proceed with the native write, or `Err((permanent, reason))`
    /// to abort before writing.
    fn check_before_write(&self) -> Result<(), (bool, String)>;

    fn on_accepted(&self) -> Result<(), SessionsError>;

    fn on_blocked_before_write(
        &self,
        state: &RunnerState,
        target: &SessionRef,
        input_id: &str,
        permanent: bool,
        reason: &str,
    ) -> Result<(), SessionsError>;

    /// Handles a `RuntimeError::is_gone()` result; returns `true` if the caller
    /// should return `SessionsError::Gone`.
    fn on_gone(&self, error: &crate::runtime::RuntimeError) -> bool;

    fn on_rejected(&self, rejection_reason: &str) -> Result<CommandRejection, SessionsError>;
}

struct CommandSend<'a> {
    target: &'a SessionRef,
    input_id: &'a str,
    dispatch_command_id: &'a str,
    content: &'a str,
    now: Timestamp,
}

fn apply_command_rejection(
    state: &RunnerState,
    target: &SessionRef,
    input_id: &str,
    rejection: CommandRejection,
) -> Result<Option<String>, StateError> {
    match rejection {
        CommandRejection::Rotate {
            new_cmd,
            failure,
            refreshed,
        } => {
            state.write::<_, StateError>(|tx| {
                let path = state::db_path(tx);
                if let Some((content, assignment, selected_content)) = refreshed {
                    tx.execute(
                        "UPDATE runtime_inputs
                         SET content = ?4, assignment = ?5, dispatch_command_id = ?6, selected_content = ?7, failure = ?8
                         WHERE runtime = ?1 AND session = ?2 AND input_id = ?3 AND waiting = 1",
                        params![
                            target.runtime.as_str(),
                            target.id.as_str(),
                            input_id,
                            content,
                            assignment,
                            new_cmd,
                            selected_content,
                            failure,
                        ],
                    )
                    .map_err(state::sql(&path))?;
                } else {
                    tx.execute(
                        "UPDATE runtime_inputs SET dispatch_command_id=?4,failure=?5 WHERE runtime=?1 AND session=?2 AND input_id=?3 AND waiting=1",
                        params![
                            target.runtime.as_str(),
                            target.id.as_str(),
                            input_id,
                            new_cmd,
                            failure,
                        ],
                    )
                    .map_err(state::sql(&path))?;
                }
                Ok(())
            })?;
            Ok(Some(new_cmd))
        }
        CommandRejection::SetAside { content_digest } => {
            state.write::<_, StateError>(|tx| {
                let path = state::db_path(tx);
                tx.execute(
                    "UPDATE runtime_inputs
                     SET state='set_aside', waiting=0, watch_run=0, failure=?4, content=?5, assignment=NULL, selected_content=NULL
                     WHERE runtime=?1 AND session=?2 AND input_id=?3 AND waiting=1",
                    params![
                        target.runtime.as_str(),
                        target.id.as_str(),
                        input_id,
                        OVERSIZED,
                        content_digest,
                    ],
                )
                .map_err(state::sql(&path))?;
                Ok(())
            })?;
            Ok(None)
        }
        CommandRejection::Fail { reason } => {
            fail_input(state, target, input_id, &reason, true)?;
            Ok(None)
        }
        CommandRejection::Defer { reason } => {
            revert_waiting_to_pending(state, target, input_id, Some(&reason))?;
            Ok(None)
        }
        CommandRejection::LeaveWaiting => Ok(None),
    }
}

fn dispatch_command_input(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    req: &CommandSend<'_>,
    policy: &dyn CommandDeliveryPolicy,
) -> Result<(), SessionsError> {
    let mut blocked: Option<(bool, String)> = None;
    let runtime_name = req.target.runtime.to_string();
    let mut before_write = || -> Result<(), crate::runtime::RuntimeError> {
        match policy.check_before_write() {
            Ok(()) => Ok(()),
            Err((permanent, reason)) => {
                blocked = Some((permanent, reason.clone()));
                Err(crate::runtime::RuntimeError::Failed {
                    runtime: runtime_name.clone(),
                    operation: policy.operation_name().to_owned(),
                    detail: reason,
                })
            }
        }
    };
    match adapter.dispatch_send(
        req.target,
        req.dispatch_command_id,
        req.content,
        &[],
        &mut before_write,
    ) {
        Ok(()) => {
            accept(state, req.target, req.input_id, req.now)?;
            policy.on_accepted()?;
            Ok(())
        }
        Err(dispatch_error) => {
            if let Some((permanent, reason)) = blocked {
                policy.on_blocked_before_write(
                    state,
                    req.target,
                    req.input_id,
                    permanent,
                    &reason,
                )?;
                return Ok(());
            }
            let inner = dispatch_error.into_inner();
            if inner.is_gone() && policy.on_gone(&inner) {
                return Err(SessionsError::Gone(req.target.clone()));
            }
            let rejected = matches!(
                inner,
                crate::runtime::RuntimeError::CommandPreviouslyRejected { .. }
            ) || adapter.send_certainly_rejected(req.target, &inner);
            if rejected {
                let rejection = policy.on_rejected(&inner.to_string())?;
                apply_command_rejection(state, req.target, req.input_id, rejection)?;
            }
            Err(SessionsError::Runtime(inner))
        }
    }
}

// ---------------------------------------------------------------------
// GitHub-mention policy adapter
// ---------------------------------------------------------------------

struct MentionPolicy<'a> {
    gate: &'a dyn MentionDeliveryGate,
    payload: &'a MentionPayload,
    content: &'a str,
    now: Timestamp,
}

impl CommandDeliveryPolicy for MentionPolicy<'_> {
    fn operation_name(&self) -> &'static str {
        "mention standing check"
    }

    fn check_before_write(&self) -> Result<(), (bool, String)> {
        self.gate
            .standing_allows(self.payload)
            .map_err(|r| (true, r))
    }

    fn on_accepted(&self) -> Result<(), SessionsError> {
        Ok(())
    }

    fn on_blocked_before_write(
        &self,
        state: &RunnerState,
        target: &SessionRef,
        input_id: &str,
        _permanent: bool,
        reason: &str,
    ) -> Result<(), SessionsError> {
        fail_input(state, target, input_id, reason, true)?;
        Ok(())
    }

    fn on_gone(&self, _error: &crate::runtime::RuntimeError) -> bool {
        false
    }

    fn on_rejected(&self, rejection_reason: &str) -> Result<CommandRejection, SessionsError> {
        match prepare_mention_turn(self.gate, self.payload, Some(self.content), self.now)? {
            PreparedMention::Ready(ready) => Ok(CommandRejection::Rotate {
                new_cmd: ready.command_id,
                failure: rejection_reason.to_owned(),
                refreshed: Some((ready.payload_json, ready.assignment_json, ready.framed)),
            }),
            PreparedMention::Oversized { content_digest } => {
                Ok(CommandRejection::SetAside { content_digest })
            }
            PreparedMention::Blocked { reason } => Ok(CommandRejection::Fail { reason }),
            PreparedMention::Defer { reason } => Ok(CommandRejection::Defer { reason }),
        }
    }
}

/// Sends a single-entry GitHub mention over the shared command-ID-correlated
/// delivery engine (`F-1` / `L-1`).
pub(crate) fn dispatch_github_mention(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    gate: &dyn MentionDeliveryGate,
    req: &MentionDispatch<'_>,
) -> Result<(), SessionsError> {
    let policy = MentionPolicy {
        gate,
        payload: req.payload,
        content: req.content,
        now: req.now,
    };
    dispatch_command_input(
        state,
        adapter,
        &CommandSend {
            target: req.target,
            input_id: req.input_id,
            dispatch_command_id: req.dispatch_command_id,
            content: req.content,
            now: req.now,
        },
        &policy,
    )
}

// ---------------------------------------------------------------------
// Task-wake policy adapter and reconciliation
// ---------------------------------------------------------------------

fn parse_task_meta(assignment: Option<&str>) -> Result<TaskInputMetadata, SessionsError> {
    let raw = assignment
        .ok_or_else(|| SessionsError::Refused("retained task input is missing metadata".into()))?;
    serde_json::from_str(raw).map_err(|e| SessionsError::Refused(e.to_string()))
}

fn retire_obsolete_task(
    state: &RunnerState,
    task_gate: &dyn TaskDeliveryGate,
    target: &SessionRef,
    input_id: &str,
    meta: &TaskInputMetadata,
    reason: &str,
) -> Result<bool, SessionsError> {
    if task_gate.cancel_unsent(meta, reason)? {
        fail_input(state, target, input_id, reason, false)?;
        tracing::info!(
            event = "task_wake_retired",
            project = %meta.project,
            todo = %meta.todo,
            key = %meta.key,
            session = %target,
            reason,
            "a task wake that can no longer be delivered is settled"
        );
        Ok(true)
    } else {
        Ok(false)
    }
}

fn pending_task_rows(
    state: &RunnerState,
    target: &SessionRef,
) -> Result<Vec<(String, Option<String>)>, StateError> {
    Ok(state
        .read(|conn, path| {
            let mut stmt = conn
                .prepare(
                    "SELECT input_id, assignment FROM runtime_inputs WHERE runtime=?1 AND session=?2 AND kind='task' AND state='pending' ORDER BY rowid",
                )
                .map_err(state::sql(path))?;
            stmt.query_map(params![target.runtime.as_str(), target.id.as_str()], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(state::sql(path))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(state::sql(path))
        })?
        .unwrap_or_default())
}

struct TaskPolicy<'a> {
    gate: &'a dyn TaskDeliveryGate,
    meta: &'a TaskInputMetadata,
    target: &'a SessionRef,
    now: Timestamp,
}

impl CommandDeliveryPolicy for TaskPolicy<'_> {
    fn operation_name(&self) -> &'static str {
        "task standing check"
    }

    fn check_before_write(&self) -> Result<(), (bool, String)> {
        match self.gate.check_standing(self.meta) {
            TaskGateOutcome::Ready => Ok(()),
            TaskGateOutcome::Defer { reason } => Err((false, reason)),
            TaskGateOutcome::Obsolete { reason } => Err((true, reason)),
        }
    }

    fn on_accepted(&self) -> Result<(), SessionsError> {
        self.gate.on_accepted(self.meta, self.target, self.now)
    }

    fn on_blocked_before_write(
        &self,
        state: &RunnerState,
        target: &SessionRef,
        input_id: &str,
        permanent: bool,
        reason: &str,
    ) -> Result<(), SessionsError> {
        if permanent {
            retire_obsolete_task(state, self.gate, target, input_id, self.meta, reason)?;
        } else {
            revert_waiting_to_pending(state, target, input_id, Some(reason))?;
        }
        Ok(())
    }

    fn on_gone(&self, error: &crate::runtime::RuntimeError) -> bool {
        self.gate.on_obstructed(
            self.meta,
            self.target,
            StalledCause::Gone,
            &error.to_string(),
            self.now,
        );
        true
    }

    fn on_rejected(&self, rejection_reason: &str) -> Result<CommandRejection, SessionsError> {
        match self.gate.check_standing(self.meta) {
            TaskGateOutcome::Ready => Ok(CommandRejection::Rotate {
                new_cmd: crate::keyed::request_id()?,
                failure: rejection_reason.to_owned(),
                refreshed: None,
            }),
            TaskGateOutcome::Obsolete { reason } => {
                if self.gate.cancel_unsent(self.meta, &reason)? {
                    Ok(CommandRejection::Fail { reason })
                } else {
                    Ok(CommandRejection::LeaveWaiting)
                }
            }
            TaskGateOutcome::Defer { reason } => Ok(CommandRejection::Defer { reason }),
        }
    }
}

fn dispatch_task_input(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    task_gate: &dyn TaskDeliveryGate,
    req: &CommandSend<'_>,
    meta: &TaskInputMetadata,
) -> Result<(), SessionsError> {
    let policy = TaskPolicy {
        gate: task_gate,
        meta,
        target: req.target,
        now: req.now,
    };
    dispatch_command_input(state, adapter, req, &policy)
}

fn dispatch_task_if_ready(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    task_gate: &dyn TaskDeliveryGate,
    req: &CommandSend<'_>,
    meta: &TaskInputMetadata,
) -> Result<(), SessionsError> {
    let thread = adapter.read_state(req.target)?;
    if thread.state() == SessionState::Gone {
        task_gate.on_obstructed(
            meta,
            req.target,
            StalledCause::Gone,
            "preparing session is archived or deleted",
            req.now,
        );
        return Err(SessionsError::Gone(req.target.clone()));
    }
    if let Err(err) = task_gate.verify_project(adapter, meta, &thread) {
        task_gate.on_obstructed(
            meta,
            req.target,
            StalledCause::Stopped,
            &err.to_string(),
            req.now,
        );
        return Err(err);
    }
    if !matches!(
        thread.state(),
        SessionState::InputReady | SessionState::EndedFailed
    ) {
        return Ok(());
    }
    dispatch_task_input(state, adapter, task_gate, req, meta)
}

pub(crate) fn handle_gone_pending_tasks(
    state: &RunnerState,
    task_gate: &dyn TaskDeliveryGate,
    target: &SessionRef,
    now: Timestamp,
) -> Result<(), SessionsError> {
    for (input_id, assignment) in pending_task_rows(state, target)? {
        let meta = parse_task_meta(assignment.as_deref())?;
        match task_gate.check_standing(&meta) {
            TaskGateOutcome::Obsolete { reason } => {
                retire_obsolete_task(state, task_gate, target, &input_id, &meta, &reason)?;
            }
            TaskGateOutcome::Ready | TaskGateOutcome::Defer { .. } => {
                task_gate.on_obstructed(
                    &meta,
                    target,
                    StalledCause::Gone,
                    "preparing session is archived or deleted",
                    now,
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn reconcile_busy_pending_tasks(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    task_gate: &dyn TaskDeliveryGate,
    target: &SessionRef,
    thread: &crate::runtime::Thread,
    now: Timestamp,
) -> Result<(), SessionsError> {
    for (input_id, assignment) in pending_task_rows(state, target)? {
        let meta = parse_task_meta(assignment.as_deref())?;
        match task_gate.check_standing(&meta) {
            TaskGateOutcome::Obsolete { reason } => {
                retire_obsolete_task(state, task_gate, target, &input_id, &meta, &reason)?;
            }
            TaskGateOutcome::Ready => {
                if let Err(err) = task_gate.verify_project(adapter, &meta, thread) {
                    task_gate.on_obstructed(
                        &meta,
                        target,
                        StalledCause::Stopped,
                        &err.to_string(),
                        now,
                    );
                    return Err(err);
                }
            }
            TaskGateOutcome::Defer { .. } => {}
        }
    }
    Ok(())
}

pub(crate) struct PendingTaskEntry<'a> {
    pub target: &'a SessionRef,
    pub thread: &'a crate::runtime::Thread,
    pub id: &'a str,
    pub content: &'a str,
    pub assignment: Option<&'a str>,
    pub now: Timestamp,
}

/// Processes one pending `InputKind::Task` entry. Returns `Ok(true)` when the
/// entry was obsolete and the caller should continue scanning pending entries,
/// or `Ok(false)` when this pass is finished (delivered or deferred).
pub(crate) fn dispatch_pending_task(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    task_gate: &dyn TaskDeliveryGate,
    entry: &PendingTaskEntry<'_>,
) -> Result<bool, SessionsError> {
    let PendingTaskEntry {
        target,
        thread,
        id: entry_id,
        content: entry_content,
        assignment: entry_assignment,
        now,
    } = *entry;
    let meta = parse_task_meta(entry_assignment)?;
    match task_gate.check_standing(&meta) {
        TaskGateOutcome::Ready => {
            if let Err(err) = task_gate.verify_project(adapter, &meta, thread) {
                task_gate.on_obstructed(
                    &meta,
                    target,
                    StalledCause::Stopped,
                    &err.to_string(),
                    now,
                );
                return Err(err);
            }
            let cmd_id = crate::keyed::request_id()?;
            let selected_ok = state.write::<_, StateError>(|tx| {
                let path = state::db_path(tx);
                let n = tx
                    .execute(
                        "UPDATE runtime_inputs SET state='selected',group_id=?3,selected_content=?4,dispatch_command_id=?5,waiting=1 WHERE runtime=?1 AND session=?2 AND input_id=?3 AND state='pending'",
                        params![
                            target.runtime.as_str(),
                            target.id.as_str(),
                            entry_id,
                            entry_content,
                            cmd_id,
                        ],
                    )
                    .map_err(state::sql(&path))?;
                Ok(n > 0)
            })?;
            if selected_ok {
                // Recheck entry-only readiness immediately before crossing the boundary.
                let fresh = adapter.read_state(target)?;
                if fresh.state() == SessionState::Gone {
                    task_gate.on_obstructed(
                        &meta,
                        target,
                        StalledCause::Gone,
                        "preparing session is archived or deleted",
                        now,
                    );
                    return Err(SessionsError::Gone(target.clone()));
                }
                if !matches!(
                    fresh.state(),
                    SessionState::InputReady | SessionState::EndedFailed
                ) {
                    revert_waiting_to_pending(state, target, entry_id, None)?;
                    return Ok(false);
                }
                dispatch_task_input(
                    state,
                    adapter,
                    task_gate,
                    &CommandSend {
                        target,
                        input_id: entry_id,
                        dispatch_command_id: &cmd_id,
                        content: entry_content,
                        now,
                    },
                    &meta,
                )?;
            }
            Ok(false)
        }
        TaskGateOutcome::Obsolete { reason } => {
            retire_obsolete_task(state, task_gate, target, entry_id, &meta, &reason)?;
            Ok(true)
        }
        TaskGateOutcome::Defer { reason } => {
            record_pending_defer(state, target, entry_id, &reason)?;
            Ok(false)
        }
    }
}

/// Correlates a waiting `kind = 'task'` wake strictly by `dispatch_command_id`
/// (never by similar text), accounting for confirmed acceptance, retiring only
/// proven-unsent obsolete reservations, rotating the command ID only on proven
/// nonacceptance, and replaying the exact immutable command on `IdleWithoutInput`.
pub(crate) fn handle_waiting_task(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    task_gate: &dyn TaskDeliveryGate,
    row: &WaitingTaskRow<'_>,
) -> Result<(), SessionsError> {
    let meta = parse_task_meta(row.assignment)?;
    let cmd_id = row.dispatch_command_id.ok_or_else(|| {
        SessionsError::Refused(format!(
            "selected task wake `{}` is missing dispatch_command_id",
            row.id
        ))
    })?;
    match adapter.observe_send(row.target, row.content, Some(cmd_id)) {
        Ok(SendEvidence::Accepted) => {
            if row.status != "accepted" {
                accept(state, row.target, row.id, row.now)?;
            }
            task_gate.on_accepted(&meta, row.target, row.now)?;
            let obs = adapter.observe_input(row.target, row.content, row.now);
            if let Ok(obs) = &obs
                && obs.state == crate::runtime::InputState::Consumed
            {
                state.write::<_, StateError>(|tx| {
                    tx.execute(
                        "UPDATE runtime_inputs SET state='entered',waiting=0,watch_run=0,entered_run=?4,failure=NULL,evidence_source=?5,evidence_at=?6 WHERE runtime=?1 AND session=?2 AND group_id=?3",
                        params![
                            row.target.runtime.as_str(),
                            row.target.id.as_str(),
                            row.id,
                            obs.reference,
                            obs.source,
                            obs.observed_at.to_string(),
                        ],
                    )
                    .map_err(state::sql(&state::db_path(tx)))?;
                    Ok(())
                })?;
                return Ok(());
            }
            if row.status == "accepted" {
                mark_unconfirmed_if_expired(state, row.target, row.id, row.accepted_at, row.now)?;
            }
            Ok(())
        }
        Ok(SendEvidence::Presence(Presence::Absent | Presence::Archived)) => {
            task_gate.on_obstructed(
                &meta,
                row.target,
                StalledCause::Gone,
                "preparing session is archived or deleted",
                row.now,
            );
            Err(SessionsError::Gone(row.target.clone()))
        }
        Err(error) if error.is_gone() => {
            task_gate.on_obstructed(
                &meta,
                row.target,
                StalledCause::Gone,
                &error.to_string(),
                row.now,
            );
            Err(SessionsError::Gone(row.target.clone()))
        }
        Ok(SendEvidence::Unresolved) => Ok(()),
        Err(error) => Err(SessionsError::Runtime(error)),
        Ok(SendEvidence::IdleWithoutInput | SendEvidence::Presence(Presence::Present)) => {
            if row.status == "accepted" {
                mark_unconfirmed_if_expired(state, row.target, row.id, row.accepted_at, row.now)?;
                return Ok(());
            }
            if !row.dispatch {
                return Ok(());
            }
            match task_gate.check_standing(&meta) {
                TaskGateOutcome::Obsolete { reason } => {
                    retire_obsolete_task(state, task_gate, row.target, row.id, &meta, &reason)?;
                    Ok(())
                }
                TaskGateOutcome::Defer { reason } => {
                    revert_waiting_to_pending(state, row.target, row.id, Some(&reason))?;
                    Ok(())
                }
                TaskGateOutcome::Ready => dispatch_task_if_ready(
                    state,
                    adapter,
                    task_gate,
                    &CommandSend {
                        target: row.target,
                        input_id: row.id,
                        dispatch_command_id: cmd_id,
                        content: row.content,
                        now: row.now,
                    },
                    &meta,
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github_mention::MentionPayload;
    use crate::inputs::{MentionDeliveryGate, MentionGateOutcome};
    use instrukt_core::home::Home;

    struct OversizedRefreshGate;

    impl MentionDeliveryGate for OversizedRefreshGate {
        fn prepare(&self, payload: &MentionPayload, _now: Timestamp) -> MentionGateOutcome {
            MentionGateOutcome::Ready {
                comment_url: payload.comment_url.clone(),
                writers: payload.writers.clone(),
                owners_only: payload.owners_only,
                stripped_body: "x".repeat(MAX_MESSAGE_BYTES + 1024),
            }
        }

        fn standing_allows(&self, _payload: &MentionPayload) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn rejected_mention_oversized_refresh_sets_aside_input() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().join("home"));
        let state = RunnerState::new(&home);
        let target = SessionRef::parse("t3:mention-oversized").unwrap();
        let payload = MentionPayload {
            project: "demo".into(),
            todo_id: "todo-1".into(),
            todo_slug: "demo-todo".into(),
            target_label: "issue #7".into(),
            comment_key: "issue-comment:1".into(),
            comment_url: "https://github.com/acme/demo/issues/7#issuecomment-1".into(),
            author_login: "owner".into(),
            writers: vec!["owner".into()],
            owners_only: false,
            comment_created_at: "2030-01-01T00:00:00Z".into(),
            stripped_body: "short".into(),
            context: None,
        };
        let payload_json = serde_json::to_string(&payload).unwrap();
        let now: Timestamp = "2030-01-01T00:00:00Z".parse().unwrap();

        state
            .write::<_, StateError>(|tx| {
                tx.execute(
                    "INSERT INTO runtime_inputs(runtime,session,input_id,intent,content,assignment,selected_content,state,kind,arrived_at,waiting,dispatch_command_id)
                     VALUES(?1,?2,'mention:1','asap',?3,'{\"role\":\"todo-owner\"}','framed','pending','github_mention',?4,1,'cmd-1')",
                    params![target.runtime.as_str(), target.id.as_str(), &payload_json, now.to_string()],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                Ok(())
            })
            .unwrap();

        let policy = MentionPolicy {
            gate: &OversizedRefreshGate,
            payload: &payload,
            content: "framed",
            now,
        };
        let rejection = policy.on_rejected("rejected").unwrap();
        assert!(matches!(rejection, CommandRejection::SetAside { .. }));
        assert_eq!(
            apply_command_rejection(&state, &target, "mention:1", rejection).unwrap(),
            None
        );

        let row: (String, i64, Option<String>, Option<String>, Option<String>) = state
            .read(|conn, path| {
                conn.query_row(
                    "SELECT state, waiting, failure, assignment, selected_content
                     FROM runtime_inputs WHERE runtime=?1 AND session=?2 AND input_id='mention:1'",
                    params![target.runtime.as_str(), target.id.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .map_err(state::sql(path))
            })
            .unwrap()
            .unwrap();
        assert_eq!(row.0, "set_aside");
        assert_eq!(row.1, 0);
        assert_eq!(row.2.as_deref(), Some(OVERSIZED));
        assert_eq!(row.3, None);
        assert_eq!(row.4, None);
    }
}
