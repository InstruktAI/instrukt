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
        let episode = format!(
            "runtime-needs-input:{}",
            run_id.as_deref().unwrap_or("active")
        );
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
    use std::collections::BTreeMap;
    use std::path::Path;

    use instrukt_core::config::AgentSelection;
    use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
    use instrukt_core::state_db::rusqlite::params;
    use instrukt_runtime::{
        Conversation, DeliveryRealization, DispatchError, ExecutionRootMode, ExecutionRootStatus,
        ProviderSnapshot, RuntimeError, RuntimeStart, SelectionOperation, SendEvidence, Thread,
        ThreadLifecycle,
    };

    use super::*;

    struct StubAdapter {
        threads: BTreeMap<String, Result<Thread, String>>,
        links: BTreeMap<String, Option<String>>,
    }

    impl CallerIdentityLookup for StubAdapter {
        fn caller_variables(&self) -> &'static [&'static str] {
            &[]
        }
        fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
            None
        }
    }

    impl RuntimeAdapter for StubAdapter {
        fn runtime_name(&self) -> &'static str {
            "t3"
        }
        fn provider_snapshot(&self, _: &Home) -> Result<ProviderSnapshot, RuntimeError> {
            unreachable!()
        }
        fn selection_realization(&self, _: SelectionOperation) -> String {
            unreachable!()
        }
        fn native_selection(&self, _: &AgentSelection) -> AgentSelection {
            unreachable!()
        }
        fn launch_scope(&self, _: &Home) -> String {
            unreachable!()
        }
        fn resolve_launch(
            &self,
            _: &RuntimeStart,
            _: Option<&SessionRef>,
        ) -> Result<RuntimeStart, RuntimeError> {
            unreachable!()
        }
        fn accepted_start(&self, _: &RuntimeStart) -> Result<bool, RuntimeError> {
            unreachable!()
        }
        fn create_thread(&self, _: &RuntimeStart) -> Result<SessionRef, RuntimeError> {
            unreachable!()
        }
        fn verify_start(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
            unreachable!()
        }
        fn verify_placement(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
            unreachable!()
        }
        fn verify_thread_project(
            &self,
            _: &Path,
            _: &Thread,
            _: Option<&str>,
        ) -> Result<(), RuntimeError> {
            unreachable!()
        }
        fn execution_root(
            &self,
            _: &Path,
            _: ExecutionRootMode,
        ) -> Result<ExecutionRootStatus, RuntimeError> {
            unreachable!()
        }
        fn delivery_realization(&self) -> DeliveryRealization {
            unreachable!()
        }
        fn supports(&self, _: instrukt_runtime::Capability) -> bool {
            false
        }
        fn observe_send(
            &self,
            _: &SessionRef,
            _: &str,
            _: Option<&str>,
        ) -> Result<SendEvidence, RuntimeError> {
            unreachable!()
        }
        fn list(&self, _: &Path) -> Result<Vec<Thread>, RuntimeError> {
            unreachable!()
        }
        fn dispatch_send(
            &self,
            _: &SessionRef,
            _: &str,
            _: &str,
            _: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
        ) -> Result<(), DispatchError> {
            unreachable!()
        }
        fn send(&self, _: &SessionRef, _: &str) -> Result<(), RuntimeError> {
            unreachable!()
        }
        fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
            match self.threads.get(&session.to_string()) {
                Some(Ok(thread)) => Ok(thread.clone()),
                Some(Err(detail)) => Err(RuntimeError::Failed {
                    runtime: "t3".into(),
                    operation: "show".into(),
                    detail: detail.clone(),
                }),
                None => Err(RuntimeError::Failed {
                    runtime: "t3".into(),
                    operation: "show".into(),
                    detail: "missing".into(),
                }),
            }
        }
        fn read_conversation(&self, _: &SessionRef) -> Result<Conversation, RuntimeError> {
            unreachable!()
        }
        fn thread_link(&self, session: &SessionRef) -> Result<Option<String>, RuntimeError> {
            Ok(self.links.get(&session.to_string()).cloned().flatten())
        }
    }

    fn thread_with(session: &str, lifecycle: ThreadLifecycle, run_id: Option<&str>) -> Thread {
        Thread {
            session: SessionRef::parse(session).unwrap(),
            project_id: None,
            title: None,
            semantic_key: None,
            lifecycle,
            branch: None,
            worktree: None,
            provider: None,
            model: None,
            interrupted: false,
            settled: false,
            settled_at: None,
            native_status: "waiting".into(),
            run_id: run_id.map(str::to_owned),
            recent_turns: Vec::new(),
            activity: None,
            native_details: serde_json::Value::Null,
        }
    }

    fn insert_standing(state: &RunnerState, key: &str, session: &str, home: &str, role: &str) {
        state
            .write::<_, StateError>(|tx| {
                tx.execute(
                    "INSERT INTO procedure_responsibilities
                     (responsibility, procedure, exact_home, subject, generation, semantic_key, checkout, declaration, request, session)
                     VALUES (?1, 'project/instrukt/procedure/host-upgrade', ?2, NULL, 1, ?1, '/tmp', ?3, '{}', ?4)",
                    params![
                        key,
                        home,
                        serde_json::json!({ "role": role }).to_string(),
                        session
                    ],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                Ok(())
            })
            .unwrap();
    }

    fn recorded_alerts(state: &RunnerState) -> Vec<OperatorAttentionNeeded> {
        state
            .read(|conn, path| {
                let mut stmt = conn
                    .prepare("SELECT payload FROM events WHERE name = ?1 ORDER BY seq")
                    .map_err(state::sql(path))?;
                let payloads = stmt
                    .query_map([OperatorAttentionNeeded::EVENT_TYPE], |row| {
                        row.get::<_, String>(0)
                    })
                    .map_err(state::sql(path))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(state::sql(path))?;
                payloads
                    .into_iter()
                    .map(|p| serde_json::from_str(&p).map_err(|e| state::invalid(path, e)))
                    .collect()
            })
            .unwrap()
            .unwrap_or_default()
    }

    #[test]
    fn needs_input_emits_once_per_run_and_suppresses_when_explicit_alert_already_logged() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let now: Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();

        insert_standing(
            &state,
            "resp:1",
            "t3:s-wait",
            "platform",
            "installation-inspector",
        );
        insert_standing(
            &state,
            "resp:2",
            "t3:s-ready",
            "project:demo",
            "sdlc-coordinator",
        );
        insert_standing(
            &state,
            "resp:3",
            "t3:s-already",
            "company:acme",
            "company-integrator",
        );

        // Pre-record an explicit operator alert on t3:s-already for run-7.
        let explicit = OperatorAttentionNeeded {
            session: SessionRef::parse("t3:s-already").unwrap(),
            role: RoleName::parse("company-integrator").unwrap(),
            procedure: Some("project/instrukt/procedure/host-upgrade".into()),
            home: crate::standing::BindingHome::Company(
                instrukt_core::ids::ProjectSlug::parse("acme").unwrap(),
            ),
            episode: "custom-ep".into(),
            summary: "Already alerted explicitly".into(),
            run_id: Some("run-7".into()),
            deep_link: None,
        };
        let env_explicit = explicit
            .envelope(&EmissionContext {
                source: instrukt_core::machine::machine_id(&home)
                    .unwrap()
                    .to_string(),
                time: now,
                project_owner: EventHomeOwner::Unresolved,
                caller_session: Some("t3:s-already".into()),
            })
            .unwrap();
        crate::event_log::record_outcome(&state, &env_explicit, EventScope::Local, now).unwrap();

        let adapter = StubAdapter {
            threads: BTreeMap::from([
                (
                    "t3:s-wait".into(),
                    Ok(thread_with(
                        "t3:s-wait",
                        ThreadLifecycle::NeedsInput { active_turn: None },
                        Some("run-1"),
                    )),
                ),
                (
                    "t3:s-ready".into(),
                    Ok(thread_with(
                        "t3:s-ready",
                        ThreadLifecycle::InputReady,
                        Some("run-2"),
                    )),
                ),
                (
                    "t3:s-already".into(),
                    Ok(thread_with(
                        "t3:s-already",
                        ThreadLifecycle::NeedsInput { active_turn: None },
                        Some("run-7"),
                    )),
                ),
            ]),
            links: BTreeMap::from([(
                "t3:s-wait".into(),
                Some("https://example.test/threads/s-wait".into()),
            )]),
        };

        assert_eq!(
            observe_waiting_with_adapter(&home, &adapter, &state, now).unwrap(),
            1
        );
        // Second observation on the same run emits nothing new.
        assert_eq!(
            observe_waiting_with_adapter(&home, &adapter, &state, now).unwrap(),
            0
        );

        let alerts = recorded_alerts(&state);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0].episode, "custom-ep");
        assert_eq!(alerts[1].session.to_string(), "t3:s-wait");
        assert_eq!(alerts[1].episode, "runtime-needs-input:run-1");
        assert_eq!(alerts[1].summary, WAITING_SUMMARY);
        assert_eq!(alerts[1].run_id.as_deref(), Some("run-1"));
        assert_eq!(
            alerts[1].deep_link.as_deref(),
            Some("https://example.test/threads/s-wait")
        );
    }
}
