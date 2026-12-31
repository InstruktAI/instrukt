//! Explicit requests and automatically observed standing waits share a local recorder.
use super::BindingHome;
use instrukt_core::capabilities::Assignment;
use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::{RoleName, SessionRef};
use jiff::Timestamp;

use crate::events::{
    AppendOutcome, EmissionContext, EventEnvelope, EventHomeOwner, OperatorAttentionNeeded,
    OperatorAttentionRequested,
};
use crate::runtime::{RuntimeAdapter, RuntimeRegistry};
use crate::sessions::{SessionState, SessionsError};
use crate::state::{self, RunnerState, StateError};
use crate::transport::EventScope;

/// Maximum length in ASCII graphic characters for an alert episode key.
const MAX_EPISODE_CHARS: usize = 128;

/// Concise summary emitted when the runner detects a waiting standing session
/// that did not emit an explicit alert during its current turn.
const WAITING_SUMMARY: &str = "Standing session is waiting for operator input.";

/// Fixed episode token for the bound feedback curator's digest readiness alert.
pub const FEEDBACK_DIGEST_EPISODE: &str = "feedback-digest";

/// Fixed operator summary for the bound feedback curator's digest readiness alert.
pub const FEEDBACK_DIGEST_SUMMARY: &str =
    "Nightly product feedback digest is ready in this thread.";

/// Refusal message when a focused feedback curator attempts a free-form alert.
pub use instrukt_core::capabilities::FOCUSED_CURATOR_ALERT_REFUSAL;

/// Whether an assignment represents a runner-owned feedback curator binding.
fn is_feedback_binding(assignment: &Assignment) -> bool {
    assignment.is_feedback_binding()
}

/// Whether a bound session is a focused feedback curator subject to the
/// free-form alert restriction.
pub fn is_focused_feedback_curator(
    assignment: &Assignment,
    caps: &instrukt_core::capabilities::Capabilities,
) -> bool {
    assignment.is_focused_feedback_curator(caps)
}

/// Explicit alert form chosen on the CLI.
pub enum AlertKind<'a> {
    /// Ordinary caller-supplied episode and summary.
    Explicit { episode: &'a str, summary: &'a str },
    /// Fixed-content readiness signal restricted to the bound feedback curator.
    FeedbackDigest,
}

/// The admitted caller and raw arguments for an explicit operator alert.
pub struct AlertRequest<'a> {
    pub caller: crate::events::SignalCaller<'a>,
    pub kind: AlertKind<'a>,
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

struct ExplicitAlertFields {
    episode: String,
    summary: String,
    run_id: Option<String>,
    deep_link: Option<String>,
    computer_name: Option<String>,
}

/// Choose the occurrence from the actual assignment. A work attempt may name
/// a procedure too, but only a standing responsibility owns a standing wait.
fn explicit_envelope(
    context: &EmissionContext,
    session: Option<&SessionRef>,
    assignment: Option<&Assignment>,
    fields: ExplicitAlertFields,
) -> Result<EventEnvelope, SessionsError> {
    let home = assignment
        .map(|a| {
            if a.platform {
                Ok(BindingHome::Platform)
            } else if let Some(project) = &a.project {
                Ok(BindingHome::Project(project.clone()))
            } else if let Some(company) = &a.company {
                Ok(BindingHome::Company(company.clone()))
            } else {
                Err(SessionsError::Refused(
                    "the assignment records no execution home".into(),
                ))
            }
        })
        .transpose()?;
    let result = if let (Some(session), Some(a), Some(home)) = (session, assignment, home.as_ref())
        && a.todo.is_none()
        && !is_feedback_binding(a)
        && let Some(procedure) = &a.procedure
    {
        OperatorAttentionNeeded {
            session: session.clone(),
            role: a.role.clone(),
            procedure: Some(procedure.to_string()),
            home: home.clone(),
            episode: fields.episode,
            summary: fields.summary,
            run_id: fields.run_id,
            deep_link: fields.deep_link,
            computer_name: fields.computer_name,
        }
        .envelope(context)
    } else {
        OperatorAttentionRequested {
            session: session.cloned(),
            role: assignment.map(|a| a.role.clone()),
            home,
            episode: fields.episode,
            summary: fields.summary,
            run_id: fields.run_id,
            deep_link: fields.deep_link,
            computer_name: fields.computer_name,
        }
        .envelope(context)
    };
    result.map_err(|error| SessionsError::Refused(error.to_string()))
}

fn record_attention_fact(
    state: &RunnerState,
    envelope: EventEnvelope,
    scope: EventScope,
    now: Timestamp,
    automatic_run: Option<(&SessionRef, &str)>,
) -> Result<(String, AppendOutcome), SessionsError> {
    let outcome = state.write::<_, StateError>(|tx| {
        if let Some((session, run_id)) = automatic_run
            && crate::event_log::has_operator_alert_for_run(tx, session, run_id)?
        {
            return Ok(AppendOutcome::AlreadyLogged);
        }
        crate::event_log::record_on(tx, &envelope, scope, now)
    })?;
    Ok((envelope.id, outcome))
}

/// Record the caller's request locally, announcing only a fresh occurrence.
pub fn alert(
    home: &Home,
    env: &Env,
    runtimes: &RuntimeRegistry,
    request: AlertRequest<'_>,
    now: Timestamp,
) -> Result<(String, AppendOutcome), SessionsError> {
    let session = request.caller.session;
    let recorded = request.caller.recorded;
    let (episode, summary, deep_link, run_id) = match request.kind {
        AlertKind::FeedbackDigest => {
            let Some(session) = session else {
                return Err(SessionsError::Refused(
                    "`events alert --feedback-digest` requires a bound feedback curator session"
                        .into(),
                ));
            };
            if !recorded.is_some_and(|(a, _)| is_feedback_binding(a)) {
                return Err(SessionsError::Refused(
                    "`events alert --feedback-digest` may only be called from the bound feedback curator session"
                        .into(),
                ));
            }
            let config = Configuration::load_global(home)?;
            match config.runner_notify()? {
                instrukt_core::config::Notify::Command(_)
                | instrukt_core::config::Notify::Connector(_) => {}
                instrukt_core::config::Notify::Off
                | instrukt_core::config::Notify::RuntimeDefault => {
                    return Err(SessionsError::Refused(
                        "cannot record feedback digest alert without an explicit `runner.notify` command or connector route; configure `runner.notify` and retry `instrukt events alert --feedback-digest`"
                            .into(),
                    ));
                }
            }
            let (raw_link, run_id) = enrich(session, runtimes, env);
            let Some(valid_link) = raw_link
                .as_deref()
                .and_then(crate::anomaly::validated_http_link)
            else {
                return Err(SessionsError::Refused(
                    "cannot record feedback digest alert without a valid http(s) thread deep link from the runtime; restore the runtime link and retry `instrukt events alert --feedback-digest`"
                        .into(),
                ));
            };
            (
                FEEDBACK_DIGEST_EPISODE.to_owned(),
                FEEDBACK_DIGEST_SUMMARY.to_owned(),
                Some(valid_link),
                run_id,
            )
        }
        AlertKind::Explicit { episode, summary } => {
            if recorded.is_some_and(|(a, caps)| is_focused_feedback_curator(a, caps)) {
                return Err(SessionsError::Refused(FOCUSED_CURATOR_ALERT_REFUSAL.into()));
            }
            let episode =
                validate_episode(episode).map_err(|why| SessionsError::Refused(why.into()))?;
            let summary =
                validate_summary(summary).map_err(|why| SessionsError::Refused(why.into()))?;
            let (deep_link, run_id) = session
                .map(|session| enrich(session, runtimes, env))
                .unwrap_or_default();
            (episode, summary, deep_link, run_id)
        }
    };
    let global = match Configuration::load_global(home) {
        Ok(cfg) => Some(cfg),
        Err(error) => {
            tracing::warn!(
                event = "alert_scope_config_load_failed",
                %error,
                "global configuration unreadable while choosing alert publication scope; defaulting to local"
            );
            None
        }
    };
    let scope = global.as_ref().map_or(EventScope::Local, |cfg| {
        crate::anomaly::alert_publication_scope(home, cfg)
    });
    let computer_name = if scope == EventScope::Cluster {
        global
            .as_ref()
            .and_then(|cfg| best_effort_computer_name(home, cfg, env, runtimes))
    } else {
        None
    };
    let context = EmissionContext {
        source: instrukt_core::machine::machine_id(home)
            .map_err(|error| SessionsError::Refused(error.to_string()))?
            .to_string(),
        time: now,
        project_owner: EventHomeOwner::Unresolved,
        caller_session: session.map(ToString::to_string),
    };
    let envelope = explicit_envelope(
        &context,
        session,
        recorded.map(|(a, _)| a),
        ExplicitAlertFields {
            episode,
            summary,
            run_id,
            deep_link,
            computer_name,
        },
    )?;
    let result = record_attention_fact(&RunnerState::new(home), envelope, scope, now, None)?;
    if result.1 == AppendOutcome::Appended {
        crate::transport::announce(home, now);
    }
    Ok(result)
}

fn best_effort_computer_name(
    home: &Home,
    config: &Configuration,
    env: &Env,
    runtimes: &RuntimeRegistry,
) -> Option<String> {
    let selected = match config.runner_runtime() {
        Ok(selected) => selected,
        Err(error) => {
            tracing::warn!(
                event = "alert_computer_name_runtime_unconfigured",
                %error,
                "runtime selection unavailable for cluster alert attribution; falling back to machine id"
            );
            return None;
        }
    };
    let adapter = match runtimes.adapter(selected.name(), env) {
        Ok(adapter) => adapter,
        Err(error) => {
            tracing::warn!(
                event = "alert_computer_name_adapter_unavailable",
                runtime = selected.name(),
                %error,
                "runtime adapter unavailable for cluster alert attribution; falling back to machine id"
            );
            return None;
        }
    };
    adapter_computer_name(adapter.as_ref(), home)
}

fn adapter_computer_name(adapter: &dyn RuntimeAdapter, home: &Home) -> Option<String> {
    match adapter.environment(home) {
        Ok(env) => env
            .label
            .as_deref()
            .and_then(crate::anomaly::sanitize_computer_name),
        Err(error) => {
            tracing::warn!(
                event = "alert_computer_name_unavailable",
                %error,
                "runtime environment label unavailable for cluster alert attribution; falling back to machine id"
            );
            None
        }
    }
}

fn enrich(
    session: &SessionRef,
    runtimes: &RuntimeRegistry,
    env: &Env,
) -> (Option<String>, Option<String>) {
    match runtimes.adapter(session.runtime.as_str(), env) {
        Ok(adapter) => {
            let deep_link = crate::anomaly::best_effort_thread_link(adapter.as_ref(), session);
            // Proceeding without run_id: operator alert delivery must not be
            // blocked when runtime state cannot be read to populate same-run
            // suppression metadata.
            let run_id = match adapter.read_state(session) {
                Ok(thread) => thread.run_id.filter(|id| !id.trim().is_empty()),
                Err(error) => {
                    tracing::warn!(
                        event = "operator_alert_run_id_lookup_failed",
                        session = %session,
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
                session = %session,
                error = %error,
                "runtime adapter unavailable while enriching operator alert"
            );
            (None, None)
        }
    }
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
    let scope = crate::anomaly::alert_publication_scope(home, &config);
    observe_waiting_with_adapter(home, adapter.as_ref(), state, scope, now)
}

fn waiting_episode(run_id: Option<&str>) -> String {
    format!("runtime-needs-input:{}", run_id.unwrap_or("active"))
}

fn observe_waiting_with_adapter(
    home: &Home,
    adapter: &dyn RuntimeAdapter,
    state: &RunnerState,
    scope: EventScope,
    now: Timestamp,
) -> Result<usize, SessionsError> {
    let standings = bound_standings(state)?;
    if standings.is_empty() {
        return Ok(0);
    }
    let mut computer: Option<String> = None;
    let computer_name = if scope == EventScope::Cluster {
        adapter_computer_name(adapter, home)
    } else {
        None
    };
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
        if thread.state() == SessionState::EndedFailed
            && let Err(error) = crate::agents::observe_capacity(home, adapter, &row.session, now)
        {
            tracing::warn!(event = "standing_capacity_unobserved", session = %row.session, %error);
        }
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
            computer_name: computer_name.clone(),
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
        let (_, outcome) = record_attention_fact(
            state,
            envelope,
            scope,
            now,
            fact.run_id.as_deref().map(|run| (&fact.session, run)),
        )?;
        if outcome == AppendOutcome::Appended {
            appended += 1;
        }
    }
    Ok(appended)
}

#[cfg(test)]
mod tests {
    use super::{BindingHome, validate_episode, validate_summary, waiting_episode};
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

    fn emit(
        session: Option<&str>,
        assignment: Option<&Assignment>,
    ) -> anyhow::Result<crate::events::EventEnvelope> {
        let session = session.map(SessionRef::parse).transpose()?;
        let context = super::EmissionContext {
            source: "computer-1".into(),
            time: "2030-01-06T09:00:00Z".parse()?,
            project_owner: super::EventHomeOwner::Unresolved,
            caller_session: session.as_ref().map(ToString::to_string),
        };
        Ok(super::explicit_envelope(
            &context,
            session.as_ref(),
            assignment,
            super::ExplicitAlertFields {
                episode: "review".into(),
                summary: "Review required".into(),
                run_id: None,
                deep_link: None,
                computer_name: None,
            },
        )?)
    }

    fn standing(mut assignment: Assignment, expected: BindingHome) -> anyhow::Result<()> {
        assignment.procedure = Some(SnippetId::parse("project/demo/procedure/inspect")?);
        let envelope = emit(Some("t3:s1"), Some(&assignment))?;
        assert_eq!(
            envelope.event_type,
            super::OperatorAttentionNeeded::EVENT_TYPE
        );
        let fact: super::OperatorAttentionNeeded = serde_json::from_value(envelope.data.into())?;
        assert_eq!(fact.role, assignment.role);
        assert_eq!(fact.session, SessionRef::parse("t3:s1")?);
        assert_eq!(
            fact.procedure,
            assignment.procedure.as_ref().map(ToString::to_string)
        );
        assert_eq!(fact.home, expected);
        assert_eq!(envelope.home, expected.event_home());
        Ok(())
    }

    #[test]
    fn platform_wait_retains_the_standing_identity() -> anyhow::Result<()> {
        let mut a = assigned(None)?;
        a.platform = true;
        standing(a, BindingHome::Platform)
    }
    #[test]
    fn project_wait_retains_the_standing_identity() -> anyhow::Result<()> {
        standing(
            assigned(Some("demo"))?,
            BindingHome::Project(ProjectSlug::parse("demo")?),
        )
    }
    #[test]
    fn company_wait_retains_the_standing_identity() -> anyhow::Result<()> {
        let mut a = assigned(None)?;
        a.company = Some(ProjectSlug::parse("acme")?);
        standing(a, BindingHome::Company(ProjectSlug::parse("acme")?))
    }

    fn requested(a: &Assignment) -> anyhow::Result<BindingHome> {
        let event = emit(Some("t3:s1"), Some(a))?;
        assert_eq!(
            event.event_type,
            super::OperatorAttentionRequested::EVENT_TYPE
        );
        let fact: super::OperatorAttentionRequested = serde_json::from_value(event.data.into())?;
        assert_eq!(fact.role.as_ref(), Some(&a.role));
        assert_eq!(fact.session, Some(SessionRef::parse("t3:s1")?));
        let home = fact
            .home
            .ok_or_else(|| anyhow::anyhow!("lost assignment home"))?;
        assert_eq!(event.home, home.event_home());
        Ok(home)
    }

    #[test]
    fn a_todo_procedure_is_still_work_and_keeps_its_episode_on_rebinding() -> anyhow::Result<()> {
        let mut a = assigned(Some("demo"))?;
        a.todo = Some("a".repeat(32));
        a.procedure = Some(SnippetId::parse("project/demo/procedure/inspect")?);
        assert_eq!(
            requested(&a)?,
            BindingHome::Project(ProjectSlug::parse("demo")?)
        );
        let work = emit(Some("t3:s1"), Some(&a))?;
        a.todo = None;
        let bound = emit(Some("t3:s1"), Some(&a))?;
        assert_eq!(work.id, bound.id);
        Ok(())
    }

    #[test]
    fn ordinary_work_keeps_its_project() -> anyhow::Result<()> {
        let mut a = assigned(Some("demo"))?;
        a.todo = Some("a".repeat(32));
        assert_eq!(
            requested(&a)?,
            BindingHome::Project(ProjectSlug::parse("demo")?)
        );
        Ok(())
    }

    #[test]
    fn conversation_alerts_keep_their_company() -> anyhow::Result<()> {
        let mut a = assigned(None)?;
        a.company = Some(ProjectSlug::parse("acme")?);
        assert_eq!(
            requested(&a)?,
            BindingHome::Company(ProjectSlug::parse("acme")?)
        );
        Ok(())
    }
    #[test]
    fn native_sessions_have_distinct_episodes_without_a_binding() -> anyhow::Result<()> {
        let event = emit(Some("t3:s1"), None)?;
        assert_eq!(
            event.event_type,
            super::OperatorAttentionRequested::EVENT_TYPE
        );
        assert_eq!(event.home, crate::events::EventHome::None);
        assert_eq!(
            event.related,
            vec![crate::events::EventRef::new(
                crate::events::ReferenceKind::Session,
                "t3:s1"
            )?]
        );
        assert_ne!(event.id, emit(Some("t3:s2"), None)?.id);
        Ok(())
    }
    #[test]
    fn feedback_curator_alert_uses_requested_occurrence_not_standing_wait() -> anyhow::Result<()> {
        let mut a = assigned(None)?;
        a.role = RoleName::parse(instrukt_core::config::FEEDBACK_CURATOR_ROLE)?;
        a.procedure = Some(SnippetId::parse(crate::keyed::FEEDBACK_CURATION_PROCEDURE)?);
        a.platform = true;
        a.key = crate::keyed::feedback_key(&"b".repeat(64))?;
        assert_eq!(requested(&a)?, BindingHome::Platform);
        Ok(())
    }

    #[test]
    fn command_line_requests_belong_to_the_emitting_computer() -> anyhow::Result<()> {
        let event = emit(None, None)?;
        assert_eq!(
            event.event_type,
            super::OperatorAttentionRequested::EVENT_TYPE
        );
        assert_eq!(
            event.subject,
            crate::events::EventRef::new(crate::events::ReferenceKind::Computer, &event.source)?
        );
        assert!(event.related.is_empty());
        assert_ne!(event.id, emit(Some("t3:s1"), None)?.id);
        Ok(())
    }
}
