//! Automatic waiting-session safety net for bound standing sessions
//! (`project/instrukt/spec/feature/runner/anomaly-notification`, `UC-AN4`).
//!
//! When a bound standing session enters `SessionState::NeedsInput` without
//! having explicitly run `instrukt events alert` during the same turn
//! (`run_id`), the runner records a local `runner.operator_attention_needed`
//! occurrence so the retained `operator-alert` consumer alerts the operator
//! once per waiting turn.

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::{RoleName, SessionRef};
use jiff::Timestamp;

use crate::events::{AppendOutcome, EmissionContext, EventHomeOwner, OperatorAttentionNeeded};
use crate::runtime::{RuntimeAdapter, RuntimeRegistry};
use crate::sessions::{SessionState, SessionsError};
use crate::state::{self, RunnerState, StateError};
use crate::transport::EventScope;

/// Concise summary emitted when the runner detects a waiting standing session
/// that did not emit an explicit alert during its current turn.
const WAITING_SUMMARY: &str = "Standing session is waiting for operator input.";

struct BoundStanding {
    session: SessionRef,
    procedure: String,
    exact_home: super::BindingHome,
    role: RoleName,
}

fn bound_standings(state: &RunnerState) -> Result<Vec<BoundStanding>, StateError> {
    state
        .read(|conn, path| {
            let mut stmt = conn
                .prepare(
                    "SELECT session, procedure, exact_home, declaration
                     FROM procedure_responsibilities
                     WHERE session IS NOT NULL
                     ORDER BY responsibility",
                )
                .map_err(state::sql(path))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))?;
            rows.into_iter()
                .map(|(session, procedure, exact_home, declaration)| {
                    let session = SessionRef::parse(&session)
                        .map_err(|error| state::invalid(path, error))?;
                    let declaration: serde_json::Value = serde_json::from_str(&declaration)
                        .map_err(|error| state::invalid(path, error))?;
                    let role = declaration["role"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            state::invalid(
                                path,
                                format!(
                                    "standing session {session} lost its initialized role; recover its assignment evidence"
                                ),
                            )
                        })?;
                    let role =
                        RoleName::parse(role).map_err(|error| state::invalid(path, error))?;
                    let exact_home = super::BindingHome::from_key(&exact_home)
                        .map_err(|error| state::invalid(path, error))?;
                    Ok(BoundStanding {
                        session,
                        procedure,
                        exact_home,
                        role,
                    })
                })
                .collect()
        })
        .map(Option::unwrap_or_default)
}

/// Observe every bound standing session and record a local
/// `runner.operator_attention_needed` event for any session currently in
/// `SessionState::NeedsInput` that has not already alerted during the same
/// runtime turn (`run_id`).
pub(crate) fn observe_waiting(
    home: &Home,
    env: &Env,
    runtimes: &RuntimeRegistry,
    state: &RunnerState,
    now: Timestamp,
) -> Result<usize, SessionsError> {
    let config = Configuration::load_global(home)?;
    if !config.runner_runtime_configured()? || config.receives_only(home) {
        return Ok(0);
    }
    let selected = config.runner_runtime()?;
    let adapter = runtimes.adapter(selected.name(), env)?;
    observe_waiting_with_adapter(home, adapter.as_ref(), state, now)
}

fn waiting_episode(run_id: Option<&str>) -> String {
    format!("runtime-needs-input:{}", run_id.unwrap_or("active"))
}

fn observe_waiting_with_adapter(
    home: &Home,
    adapter: &dyn RuntimeAdapter,
    state: &RunnerState,
    now: Timestamp,
) -> Result<usize, SessionsError> {
    let standings = bound_standings(state)?;
    if standings.is_empty() {
        return Ok(0);
    }
    let mut computer: Option<String> = None;
    let mut appended = 0usize;
    for row in standings {
        // Proceeding past an unreadable session: one broken runtime query must
        // not block waiting-state detection for other bound standing sessions.
        let thread = match adapter.read_state(&row.session) {
            Ok(thread) => thread,
            Err(error) => {
                tracing::warn!(
                    event = "standing_wait_state_read_failed",
                    session = %row.session,
                    procedure = %row.procedure,
                    home = %row.exact_home,
                    error = %error,
                    "skipping standing wait check for unreadable session"
                );
                continue;
            }
        };
        if thread.state() != SessionState::NeedsInput {
            continue;
        }
        let source = match &computer {
            Some(source) => source.clone(),
            None => {
                let id = instrukt_core::machine::machine_id(home)
                    .map_err(|error| SessionsError::Refused(error.to_string()))?
                    .to_string();
                computer = Some(id.clone());
                id
            }
        };
        let run_id = thread.run_id.filter(|id| !id.trim().is_empty());
        let episode = waiting_episode(run_id.as_deref());
        let deep_link = crate::anomaly::best_effort_thread_link(adapter, &row.session);
        let fact = OperatorAttentionNeeded {
            session: row.session.clone(),
            role: row.role,
            procedure: Some(row.procedure),
            home: row.exact_home,
            episode,
            summary: WAITING_SUMMARY.into(),
            run_id: run_id.clone(),
            deep_link,
        };
        let context = EmissionContext {
            source,
            time: now,
            project_owner: EventHomeOwner::Unresolved,
            caller_session: None,
        };
        let envelope = fact
            .envelope(&context)
            .map_err(|error| SessionsError::Refused(error.to_string()))?;
        let outcome = state.write::<_, StateError>(|tx| {
            if let Some(run_id) = run_id.as_deref()
                && crate::event_log::has_operator_alert_for_run(tx, &row.session, run_id)?
            {
                return Ok(AppendOutcome::AlreadyLogged);
            }
            crate::event_log::record_on(tx, &envelope, EventScope::Local, now)
        })?;
        if outcome == AppendOutcome::Appended {
            appended += 1;
        }
    }
    Ok(appended)
}

#[cfg(test)]
mod tests {
    use super::waiting_episode;

    #[test]
    fn waiting_episode_scopes_by_run_id_or_active_fallback() {
        assert_eq!(waiting_episode(Some("run-1")), "runtime-needs-input:run-1");
        assert_eq!(waiting_episode(None), "runtime-needs-input:active");
    }
}
