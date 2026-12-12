//! Standing-session operator alerting (`anomaly-notification`, `UC-AN3` & `UC-AN4`):
//! owns both explicit `instrukt events alert` recording and the automatic
//! `SessionState::NeedsInput` waiting-session safety net for bound standing
//! sessions, sharing one `runner.operator_attention_needed` emission boundary.

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::{RoleName, SessionRef};
use jiff::Timestamp;

use crate::events::{AppendOutcome, EmissionContext, EventHomeOwner, OperatorAttentionNeeded};
use crate::runtime::{RuntimeAdapter, RuntimeRegistry};
use crate::sessions::{SessionState, SessionsError};
use crate::state::{self, RunnerState, StateError};
use crate::transport::EventScope;

/// Maximum length in ASCII graphic characters for a standing alert episode key.
const MAX_EPISODE_CHARS: usize = 128;

/// Concise summary emitted when the runner detects a waiting standing session
/// that did not emit an explicit alert during its current turn.
const WAITING_SUMMARY: &str = "Standing session is waiting for operator input.";

struct StandingAlertCaller {
    session: instrukt_core::ids::SessionRef,
    role: instrukt_core::ids::RoleName,
    procedure: String,
    home: super::BindingHome,
}

fn standing_alert_caller(
    session: Option<instrukt_core::ids::SessionRef>,
    assignment: Option<&instrukt_core::capabilities::Assignment>,
) -> Result<StandingAlertCaller, &'static str> {
    let Some(session) = session else {
        return Err(
            "only a bound standing session may run `instrukt events alert`; this caller has no active runtime session",
        );
    };
    let Some(assignment) = assignment else {
        return Err(
            "only a bound standing session may run `instrukt events alert`; this session has no recorded standing assignment",
        );
    };
    if assignment.todo.is_some() {
        return Err(
            "todo sessions cannot run `instrukt events alert`; escalate through `instrukt events raise` or return to your dispatcher",
        );
    }
    let Some(procedure) = &assignment.procedure else {
        return Err(
            "only a bound standing session may run `instrukt events alert`; company conversations reply through `instrukt company reply` instead of alerting the operator directly",
        );
    };
    let home = if assignment.platform {
        super::BindingHome::Platform
    } else if let Some(project) = &assignment.project {
        super::BindingHome::Project(project.clone())
    } else if let Some(company) = &assignment.company {
        super::BindingHome::Company(company.clone())
    } else {
        return Err(
            "this standing session's assignment records no execution home; recover its standing key before alerting the operator",
        );
    };
    Ok(StandingAlertCaller {
        session,
        role: assignment.role.clone(),
        procedure: procedure.to_string(),
        home,
    })
}

/// Caller identity and raw arguments for an explicit standing operator alert.
pub struct StandingAlertRequest<'a> {
    pub caller: crate::events::SignalCaller<'a>,
    pub episode: &'a str,
    pub summary: &'a str,
}

fn validate_episode(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("--episode must not be empty");
    }
    if trimmed.len() > MAX_EPISODE_CHARS {
        return Err("--episode must be at most 128 characters");
    }
    if !trimmed.chars().all(|ch| ch.is_ascii_graphic()) {
        return Err("--episode must contain only printable non-whitespace ASCII characters");
    }
    Ok(trimmed.to_owned())
}

fn validate_summary(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("--summary must not be empty");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("--summary must be a single line without control characters");
    }
    if trimmed.chars().count() > crate::anomaly::MAX_SUMMARY_CHARS {
        return Err("--summary must be at most 240 characters");
    }
    Ok(trimmed.to_owned())
}

fn record_attention_fact(
    state: &RunnerState,
    source: String,
    now: Timestamp,
    caller_session: Option<String>,
    fact: OperatorAttentionNeeded,
    suppress_same_run: bool,
) -> Result<(String, AppendOutcome), SessionsError> {
    let session = fact.session.clone();
    let run_id = fact.run_id.clone();
    let context = EmissionContext {
        source,
        time: now,
        project_owner: EventHomeOwner::Unresolved,
        caller_session,
    };
    let envelope = fact
        .envelope(&context)
        .map_err(|error| SessionsError::Refused(error.to_string()))?;
    let outcome = state.write::<_, StateError>(|tx| {
        if suppress_same_run
            && let Some(run_id) = run_id.as_deref()
            && crate::event_log::has_operator_alert_for_run(tx, &session, run_id)?
        {
            return Ok(AppendOutcome::AlreadyLogged);
        }
        crate::event_log::record_on(tx, &envelope, EventScope::Local, now)
    })?;
    Ok((envelope.id, outcome))
}

/// Record an explicit `runner.operator_attention_needed` fact from a bound
/// standing session: validates episode and summary, best-effort enriches
/// `deep_link` and `run_id` from the runtime adapter, and appends once per
/// `(session, episode)` to the local event log.
pub fn alert(
    home: &Home,
    env: &Env,
    runtimes: &RuntimeRegistry,
    request: StandingAlertRequest<'_>,
    now: Timestamp,
) -> Result<(String, AppendOutcome), SessionsError> {
    let caller = standing_alert_caller(
        request.caller.session.cloned(),
        request.caller.recorded.map(|(a, _)| a),
    )
    .map_err(|why| SessionsError::Refused(why.into()))?;
    let episode =
        validate_episode(request.episode).map_err(|msg| SessionsError::Refused(msg.into()))?;
    let summary =
        validate_summary(request.summary).map_err(|msg| SessionsError::Refused(msg.into()))?;
    let (deep_link, run_id) = match runtimes.adapter(caller.session.runtime.as_str(), env) {
        Ok(adapter) => {
            let deep_link =
                crate::anomaly::best_effort_thread_link(adapter.as_ref(), &caller.session);
            // Proceeding without run_id: operator alert delivery must not be
            // blocked when runtime state cannot be read to populate same-run
            // suppression metadata.
            let run_id = match adapter.read_state(&caller.session) {
                Ok(thread) => thread.run_id.filter(|id| !id.trim().is_empty()),
                Err(error) => {
                    tracing::warn!(
                        event = "operator_alert_run_id_lookup_failed",
                        session = %caller.session,
                        error = %error,
                        "continuing operator alert without runtime run_id"
                    );
                    None
                }
            };
            (deep_link, run_id)
        }
        Err(error) => {
            tracing::warn!(
                event = "operator_alert_run_id_lookup_failed",
                session = %caller.session,
                error = %error,
                "runtime adapter unavailable while enriching operator alert"
            );
            (None, None)
        }
    };
    let source = instrukt_core::machine::machine_id(home)
        .map_err(|error| SessionsError::Refused(error.to_string()))?
        .to_string();
    let caller_session = Some(caller.session.to_string());
    let fact = OperatorAttentionNeeded {
        session: caller.session,
        role: caller.role,
        procedure: Some(caller.procedure),
        home: caller.home,
        episode,
        summary,
        run_id,
        deep_link,
    };
    let result = record_attention_fact(
        &RunnerState::new(home),
        source,
        now,
        caller_session,
        fact,
        false,
    )?;
    if result.1 == AppendOutcome::Appended {
        crate::transport::announce(home, now);
    }
    Ok(result)
}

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
            session: row.session,
            role: row.role,
            procedure: Some(row.procedure),
            home: row.exact_home,
            episode,
            summary: WAITING_SUMMARY.into(),
            run_id,
            deep_link,
        };
        let (_, outcome) = record_attention_fact(state, source, now, None, fact, true)?;
        if outcome == AppendOutcome::Appended {
            appended += 1;
        }
    }
    Ok(appended)
}

#[cfg(test)]
mod tests {
    use super::{validate_episode, validate_summary, waiting_episode};
    use instrukt_core::{
        capabilities::Assignment,
        ids::{ProjectSlug, RoleName, SessionRef, SnippetId},
    };

    #[test]
    fn waiting_episode_uses_run_id_when_present() {
        assert_eq!(waiting_episode(Some("run-1")), "runtime-needs-input:run-1");
    }

    #[test]
    fn waiting_episode_falls_back_to_active_when_run_id_absent() {
        assert_eq!(waiting_episode(None), "runtime-needs-input:active");
    }

    #[test]
    fn validate_episode_trims_valid_ascii_key() {
        assert_eq!(
            validate_episode(" host-upgrade:0.2.0 "),
            Ok("host-upgrade:0.2.0".into())
        );
    }

    #[test]
    fn validate_episode_rejects_empty_input() {
        assert!(validate_episode("   ").is_err());
    }

    #[test]
    fn validate_episode_rejects_whitespace_inside_key() {
        assert!(validate_episode("has space").is_err());
    }

    #[test]
    fn validate_episode_rejects_over_128_chars() {
        assert!(validate_episode(&"a".repeat(129)).is_err());
    }

    #[test]
    fn validate_summary_trims_valid_single_line() {
        assert_eq!(
            validate_summary(" Host binary upgrade required "),
            Ok("Host binary upgrade required".into())
        );
    }

    #[test]
    fn validate_summary_rejects_empty_input() {
        assert!(validate_summary("   ").is_err());
    }

    #[test]
    fn validate_summary_rejects_control_characters() {
        assert!(validate_summary("line1\nline2").is_err());
    }

    #[test]
    fn validate_summary_rejects_over_max_chars() {
        assert!(validate_summary(&"x".repeat(241)).is_err());
    }
    fn assigned(project: Option<&str>) -> anyhow::Result<Assignment> {
        Ok(Assignment {
            worker: false,
            role: RoleName::parse("sdlc-coordinator")?,
            project: project.map(ProjectSlug::parse).transpose()?,
            procedure: None,
            todo: None,
            workspace: None,
            key: "standing".into(),
            platform: false,
            company: None,
            dispatcher: None,
        })
    }

    #[test]
    fn alert_caller_admits_platform_standing_session() -> anyhow::Result<()> {
        let mut assignment = assigned(None)?;
        assignment.platform = true;
        assignment.procedure = Some(SnippetId::parse("project/instrukt/procedure/host-upgrade")?);
        let caller =
            super::standing_alert_caller(Some(SessionRef::parse("t3:s1")?), Some(&assignment))
                .map_err(anyhow::Error::msg)?;
        assert_eq!(caller.home, crate::standing::BindingHome::Platform);
        Ok(())
    }

    #[test]
    fn alert_caller_admits_project_standing_session() -> anyhow::Result<()> {
        let mut assignment = assigned(Some("demo"))?;
        assignment.procedure = Some(SnippetId::parse("project/instrukt/procedure/host-upgrade")?);
        let caller =
            super::standing_alert_caller(Some(SessionRef::parse("t3:s1")?), Some(&assignment))
                .map_err(anyhow::Error::msg)?;
        assert_eq!(
            caller.home,
            crate::standing::BindingHome::Project(ProjectSlug::parse("demo")?)
        );
        Ok(())
    }

    #[test]
    fn alert_caller_admits_company_standing_session() -> anyhow::Result<()> {
        let mut assignment = assigned(None)?;
        assignment.company = Some(ProjectSlug::parse("acme")?);
        assignment.procedure = Some(SnippetId::parse("project/instrukt/procedure/host-upgrade")?);
        let caller =
            super::standing_alert_caller(Some(SessionRef::parse("t3:s1")?), Some(&assignment))
                .map_err(anyhow::Error::msg)?;
        assert_eq!(
            caller.home,
            crate::standing::BindingHome::Company(ProjectSlug::parse("acme")?)
        );
        Ok(())
    }

    #[test]
    fn alert_caller_refuses_todo_session() -> anyhow::Result<()> {
        let mut assignment = assigned(Some("demo"))?;
        assignment.todo = Some("a".repeat(32));
        assert!(
            super::standing_alert_caller(Some(SessionRef::parse("t3:s1")?), Some(&assignment))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn alert_caller_refuses_company_conversation_without_procedure() -> anyhow::Result<()> {
        let mut assignment = assigned(None)?;
        assignment.company = Some(ProjectSlug::parse("acme")?);
        assert!(
            super::standing_alert_caller(Some(SessionRef::parse("t3:s1")?), Some(&assignment))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn alert_caller_refuses_session_without_assignment() -> anyhow::Result<()> {
        assert!(super::standing_alert_caller(Some(SessionRef::parse("t3:s1")?), None).is_err());
        Ok(())
    }

    #[test]
    fn alert_caller_refuses_caller_without_session() -> anyhow::Result<()> {
        assert!(super::standing_alert_caller(None, None).is_err());
        Ok(())
    }
}
