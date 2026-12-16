//! Task-wake delivery and command-ID reconciliation helpers owned by `inputs`.

use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoId, TodoSlug};
use instrukt_core::state_db::rusqlite::params;
use jiff::Timestamp;

use crate::events::StalledCause;
use crate::inputs::{INPUT_WAIT_BOUND, accept};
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

pub(crate) struct TaskDispatch<'a> {
    pub target: &'a SessionRef,
    pub input_id: &'a str,
    pub dispatch_command_id: &'a str,
    pub content: &'a str,
    pub meta: &'a TaskInputMetadata,
    pub now: Timestamp,
}

pub(crate) fn parse_task_meta(
    assignment: Option<&str>,
) -> Result<TaskInputMetadata, SessionsError> {
    let raw = assignment
        .ok_or_else(|| SessionsError::Refused("retained task input is missing metadata".into()))?;
    serde_json::from_str(raw).map_err(|e| SessionsError::Refused(e.to_string()))
}

pub(crate) fn fail_task_input(
    state: &RunnerState,
    target: &SessionRef,
    input_id: &str,
    reason: &str,
) -> Result<(), StateError> {
    state.write(|tx| {
        tx.execute(
            "UPDATE runtime_inputs SET state='failed',waiting=0,watch_run=0,failure=?4 WHERE runtime=?1 AND session=?2 AND input_id=?3",
            params![target.runtime.as_str(), target.id.as_str(), input_id, reason],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        Ok(())
    })
}

pub(crate) fn revert_unsent_task_to_pending(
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

pub(crate) fn handle_gone_pending_tasks(
    state: &RunnerState,
    task_gate: &dyn TaskDeliveryGate,
    target: &SessionRef,
    now: Timestamp,
) -> Result<(), SessionsError> {
    let rows = state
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
        .unwrap_or_default();
    for (input_id, assignment) in rows {
        let meta = parse_task_meta(assignment.as_deref())?;
        match task_gate.check_standing(&meta) {
            TaskGateOutcome::Obsolete { reason } => {
                if task_gate.cancel_unsent(&meta, &reason)? {
                    fail_task_input(state, target, &input_id, &reason)?;
                }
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
    let rows = state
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
        .unwrap_or_default();
    for (input_id, assignment) in rows {
        let meta = parse_task_meta(assignment.as_deref())?;
        match task_gate.check_standing(&meta) {
            TaskGateOutcome::Obsolete { reason } => {
                if task_gate.cancel_unsent(&meta, &reason)? {
                    fail_task_input(state, target, &input_id, &reason)?;
                }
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
    let evidence = adapter.observe_send(row.target, row.content, Some(cmd_id));
    match evidence {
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
                let accepted_ts = row.accepted_at.parse::<Timestamp>().map_err(|error| {
                    SessionsError::Refused(format!("invalid input acceptance time: {error}"))
                })?;
                if row.now.duration_since(accepted_ts) >= INPUT_WAIT_BOUND {
                    state.write::<_, StateError>(|tx| {
                        tx.execute(
                            "UPDATE runtime_inputs SET state='unconfirmed',waiting=0,watch_run=0,failure=?4 WHERE runtime=?1 AND session=?2 AND group_id=?3",
                            params![
                                row.target.runtime.as_str(),
                                row.target.id.as_str(),
                                row.id,
                                "input consumption unconfirmed after the input wait bound",
                            ],
                        )
                        .map_err(state::sql(&state::db_path(tx)))?;
                        Ok(())
                    })?;
                    return Ok(());
                }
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
        Ok(SendEvidence::Rejected) => {
            if row.status == "accepted" {
                return Ok(());
            }
            match task_gate.check_standing(&meta) {
                TaskGateOutcome::Obsolete { reason } => {
                    if task_gate.cancel_unsent(&meta, &reason)? {
                        fail_task_input(state, row.target, row.id, &reason)?;
                    }
                    Ok(())
                }
                TaskGateOutcome::Defer { reason } => {
                    revert_unsent_task_to_pending(state, row.target, row.id, Some(&reason))?;
                    Ok(())
                }
                TaskGateOutcome::Ready => {
                    let new_cmd = crate::keyed::request_id()?;
                    state.write::<_, StateError>(|tx| {
                        tx.execute(
                            "UPDATE runtime_inputs SET dispatch_command_id=?4,failure='previous command rejected before acceptance' WHERE runtime=?1 AND session=?2 AND input_id=?3 AND waiting=1",
                            params![
                                row.target.runtime.as_str(),
                                row.target.id.as_str(),
                                row.id,
                                new_cmd,
                            ],
                        )
                        .map_err(state::sql(&state::db_path(tx)))?;
                        Ok(())
                    })?;
                    if !row.dispatch {
                        return Ok(());
                    }
                    let thread = adapter.read_state(row.target)?;
                    if thread.state() == SessionState::Gone {
                        task_gate.on_obstructed(
                            &meta,
                            row.target,
                            StalledCause::Gone,
                            "preparing session is archived or deleted",
                            row.now,
                        );
                        return Err(SessionsError::Gone(row.target.clone()));
                    }
                    if let Err(err) = task_gate.verify_project(adapter, &meta, &thread) {
                        task_gate.on_obstructed(
                            &meta,
                            row.target,
                            StalledCause::Stopped,
                            &err.to_string(),
                            row.now,
                        );
                        return Err(err);
                    }
                    if !matches!(
                        thread.state(),
                        SessionState::InputReady | SessionState::EndedFailed
                    ) {
                        return Ok(());
                    }
                    dispatch_task_input(
                        state,
                        adapter,
                        task_gate,
                        &TaskDispatch {
                            target: row.target,
                            input_id: row.id,
                            dispatch_command_id: &new_cmd,
                            content: row.content,
                            meta: &meta,
                            now: row.now,
                        },
                    )
                }
            }
        }
        Ok(SendEvidence::IdleWithoutInput | SendEvidence::Presence(Presence::Present)) => {
            if row.status == "accepted" {
                let accepted_ts = row.accepted_at.parse::<Timestamp>().map_err(|error| {
                    SessionsError::Refused(format!("invalid input acceptance time: {error}"))
                })?;
                if row.now.duration_since(accepted_ts) >= INPUT_WAIT_BOUND {
                    state.write::<_, StateError>(|tx| {
                        tx.execute(
                            "UPDATE runtime_inputs SET state='unconfirmed',waiting=0,watch_run=0,failure=?4 WHERE runtime=?1 AND session=?2 AND group_id=?3",
                            params![
                                row.target.runtime.as_str(),
                                row.target.id.as_str(),
                                row.id,
                                "input consumption unconfirmed after the input wait bound",
                            ],
                        )
                        .map_err(state::sql(&state::db_path(tx)))?;
                        Ok(())
                    })?;
                }
                return Ok(());
            }
            if !row.dispatch {
                return Ok(());
            }
            match task_gate.check_standing(&meta) {
                TaskGateOutcome::Obsolete { reason } => {
                    if task_gate.cancel_unsent(&meta, &reason)? {
                        fail_task_input(state, row.target, row.id, &reason)?;
                    }
                    Ok(())
                }
                TaskGateOutcome::Defer { reason } => {
                    revert_unsent_task_to_pending(state, row.target, row.id, Some(&reason))?;
                    Ok(())
                }
                TaskGateOutcome::Ready => {
                    let thread = adapter.read_state(row.target)?;
                    if thread.state() == SessionState::Gone {
                        task_gate.on_obstructed(
                            &meta,
                            row.target,
                            StalledCause::Gone,
                            "preparing session is archived or deleted",
                            row.now,
                        );
                        return Err(SessionsError::Gone(row.target.clone()));
                    }
                    if let Err(err) = task_gate.verify_project(adapter, &meta, &thread) {
                        task_gate.on_obstructed(
                            &meta,
                            row.target,
                            StalledCause::Stopped,
                            &err.to_string(),
                            row.now,
                        );
                        return Err(err);
                    }
                    if !matches!(
                        thread.state(),
                        SessionState::InputReady | SessionState::EndedFailed
                    ) {
                        return Ok(());
                    }
                    dispatch_task_input(
                        state,
                        adapter,
                        task_gate,
                        &TaskDispatch {
                            target: row.target,
                            input_id: row.id,
                            dispatch_command_id: cmd_id,
                            content: row.content,
                            meta: &meta,
                            now: row.now,
                        },
                    )
                }
            }
        }
    }
}

/// Sends a single entry-only task wake over `RuntimeAdapter::dispatch_send`,
/// rechecking live work and admission standing in `before_write` outside all
/// SQLite locks. Replaces `dispatch_command_id` ONLY on proven nonacceptance.
pub(crate) fn dispatch_task_input(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    task_gate: &dyn TaskDeliveryGate,
    req: &TaskDispatch<'_>,
) -> Result<(), SessionsError> {
    let TaskDispatch {
        target,
        input_id,
        dispatch_command_id,
        content,
        meta,
        now,
    } = *req;
    let mut blocked: Option<(bool, String)> = None;
    let runtime_name = target.runtime.to_string();
    let mut before_write = || -> Result<(), crate::runtime::RuntimeError> {
        match task_gate.check_standing(meta) {
            TaskGateOutcome::Ready => Ok(()),
            TaskGateOutcome::Defer { reason } => {
                blocked = Some((false, reason.clone()));
                Err(crate::runtime::RuntimeError::Failed {
                    runtime: runtime_name.clone(),
                    operation: "task standing check".to_owned(),
                    detail: reason,
                })
            }
            TaskGateOutcome::Obsolete { reason } => {
                blocked = Some((true, reason.clone()));
                Err(crate::runtime::RuntimeError::Failed {
                    runtime: runtime_name.clone(),
                    operation: "task standing check".to_owned(),
                    detail: reason,
                })
            }
        }
    };
    match adapter.dispatch_send(target, dispatch_command_id, content, &[], &mut before_write) {
        Ok(()) => {
            accept(state, target, input_id, now)?;
            task_gate.on_accepted(meta, target, now)?;
            Ok(())
        }
        Err(dispatch_error) => {
            if let Some((obsolete, reason)) = blocked {
                if obsolete {
                    if task_gate.cancel_unsent(meta, &reason)? {
                        fail_task_input(state, target, input_id, &reason)?;
                    }
                } else {
                    revert_unsent_task_to_pending(state, target, input_id, Some(&reason))?;
                }
                return Ok(());
            }
            let inner = dispatch_error.into_inner();
            if inner.is_gone() {
                task_gate.on_obstructed(meta, target, StalledCause::Gone, &inner.to_string(), now);
                return Err(SessionsError::Gone(target.clone()));
            }
            let rejected = matches!(
                inner,
                crate::runtime::RuntimeError::CommandPreviouslyRejected { .. }
            ) || adapter.send_certainly_rejected(target, &inner);
            if rejected {
                let reason = inner.to_string();
                match task_gate.check_standing(meta) {
                    TaskGateOutcome::Ready => {
                        let new_cmd = crate::keyed::request_id()?;
                        state.write::<_, StateError>(|tx| {
                            tx.execute(
                                "UPDATE runtime_inputs SET dispatch_command_id=?4,failure=?5 WHERE runtime=?1 AND session=?2 AND input_id=?3 AND waiting=1",
                                params![
                                    target.runtime.as_str(),
                                    target.id.as_str(),
                                    input_id,
                                    new_cmd,
                                    reason,
                                ],
                            )
                            .map_err(state::sql(&state::db_path(tx)))?;
                            Ok(())
                        })?;
                    }
                    TaskGateOutcome::Obsolete {
                        reason: obsolete_reason,
                    } => {
                        if task_gate.cancel_unsent(meta, &obsolete_reason)? {
                            fail_task_input(state, target, input_id, &obsolete_reason)?;
                        }
                    }
                    TaskGateOutcome::Defer {
                        reason: defer_reason,
                    } => {
                        revert_unsent_task_to_pending(
                            state,
                            target,
                            input_id,
                            Some(&defer_reason),
                        )?;
                    }
                }
            }
            Err(SessionsError::Runtime(inner))
        }
    }
}
