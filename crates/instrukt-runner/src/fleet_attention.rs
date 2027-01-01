//! Fleet attention (`fleet-attention`): which facts of a project's active
//! work are attention conditions, their `runner.attention.*` events and the
//! project's attention episode.
//!
//! Work calls [`record`] inside the transaction of every change it makes on
//! this computer to a todo's status, hold or attempts, passing that change's
//! facts; the runner decides which of them are conditions and appends their
//! events in the same transaction. The runner's own observations append
//! through [`condition`]. Every append that is new opens the project's
//! episode while runnable work remains; the change that leaves no runnable
//! work closes it with `runner.attention.fleet_quiet`. An agent raises the
//! conditions only its judgment establishes through [`raise`], within the
//! selected project.

use instrukt_core::config::{Configuration, Env, HomeOwner, Module, home_owner, module_enabled};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoId, TodoSlug};
use instrukt_core::machine::MachineId;
use instrukt_core::publication::PublishedRecord;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, Transaction, params};
use jiff::Timestamp;

use crate::event_log;
use crate::events::{
    AppendOutcome, AttentionHoldSource, EmissionContext, Event, EventHomeOwner, EventLogError,
    occurrence_id,
};
use crate::interfaces::{
    AdhocTurnNotice, AdhocTurnReply, CompanyPorts, FleetRecord, HistoryScope, RunnerWiring,
    SessionBindings, WorkInterfaceError,
};
use crate::state::{self, RunnerState, StateError};

/// A dispatch hold as one side of a record change carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldFact {
    pub source: AttentionHoldSource,
    pub reason: String,
    pub placed_at: Timestamp,
}

/// An attempt the change records as failed, with how many earlier attempts
/// of the same role on the todo had already failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedAttempt {
    pub role: RoleName,
    pub attempt: u64,
    pub reason: String,
    pub earlier_failures: usize,
}

/// The facts of one change work makes to a todo's status, hold or attempts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordChange {
    pub project: ProjectSlug,
    pub todo: TodoSlug,
    /// The todo's durable identity, which a later todo reusing its slug
    /// never shares.
    pub todo_id: TodoId,
    pub hold_before: Option<HoldFact>,
    pub hold_after: Option<HoldFact>,
    /// The todo was active before the change and is not after it.
    pub left_active: bool,
    pub failed_attempt: Option<FailedAttempt>,
    /// After the change, the project has an active todo that is unheld and
    /// not a structural holder.
    pub runnable_remains: bool,
}

/// Appends the conditions `change` establishes, inside work's transaction
/// `tx`, and opens or closes the project's attention episode.
pub fn record(
    tx: &Transaction<'_>,
    home: &Home,
    now: Timestamp,
    change: &RecordChange,
) -> Result<(), EventLogError> {
    let conditions = conditions(change);
    let closing = !change.runnable_remains && open_episode_of(tx, &change.project)?.is_some();
    if conditions.is_empty() && !closing {
        return Ok(());
    }
    let context = context(home, now, None)?;
    for event in &conditions {
        condition(tx, &context, event, change.runnable_remains)?;
    }
    if closing {
        close_episode(tx, &context, &change.project, &change.todo)?;
    }
    Ok(())
}

/// The condition events `change` establishes: a hold released and one
/// placed (a replacement both), and a role's repeated failure.
fn conditions(change: &RecordChange) -> Vec<Event> {
    let project = &change.project;
    let todo = &change.todo;
    let moved = |a: &HoldFact, b: &HoldFact| a.placed_at != b.placed_at || a.source != b.source;
    let mut events = Vec::new();
    if let Some(before) = &change.hold_before
        && change
            .hold_after
            .as_ref()
            .is_none_or(|after| moved(before, after))
    {
        events.push(Event::AttentionHoldReleased {
            project: project.clone(),
            todo: todo.clone(),
            source: before.source,
            placed_at: before.placed_at,
        });
    }
    if let Some(after) = &change.hold_after
        && change
            .hold_before
            .as_ref()
            .is_none_or(|before| moved(before, after))
    {
        events.push(Event::AttentionHoldPlaced {
            project: project.clone(),
            todo: todo.clone(),
            source: after.source,
            reason: after.reason.clone(),
            placed_at: after.placed_at,
        });
    }
    if let Some(failed) = &change.failed_attempt
        && failed.earlier_failures > 0
    {
        events.push(Event::AttentionAttemptsFailing {
            project: project.clone(),
            todo: todo.clone(),
            todo_id: change.todo_id.clone(),
            role: failed.role.clone(),
            attempt: failed.attempt,
            reason: failed.reason.clone(),
        });
    }
    events
}

/// Appends the condition `event` in `tx`; a new occurrence opens the
/// project's episode when `runnable` work remains.
pub(crate) fn condition(
    tx: &Transaction<'_>,
    context: &EmissionContext,
    event: &Event,
    runnable: bool,
) -> Result<AppendOutcome, EventLogError> {
    let outcome = event_log::append(tx, event, context)?;
    if outcome == AppendOutcome::Appended {
        open_episode(tx, event.project(), &event.occurrence_id(), runnable)?;
    }
    Ok(outcome)
}

/// Opens `project`'s attention episode, recording `opened_by` as the
/// occurrence that opened it, when `runnable` work remains; an episode
/// already open keeps the occurrence that opened it.
pub fn open_episode(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    opened_by: &str,
    runnable: bool,
) -> Result<(), StateError> {
    if !runnable {
        return Ok(());
    }
    tx.execute(
        "INSERT OR IGNORE INTO attention_episodes (project, opened_by) VALUES (?1, ?2)",
        params![project.as_str(), opened_by],
    )
    .map_err(state::sql(&state::db_path(tx)))?;
    Ok(())
}

/// Ends `project`'s open episode with `runner.attention.fleet_quiet` about
/// `todo`, the todo whose change closed it; with none open, nothing.
fn close_episode(
    tx: &Transaction<'_>,
    context: &EmissionContext,
    project: &ProjectSlug,
    todo: &TodoSlug,
) -> Result<(), EventLogError> {
    let Some(opened_by) = open_episode_of(tx, project)? else {
        return Ok(());
    };
    let quiet = Event::AttentionFleetQuiet {
        project: project.clone(),
        todo: todo.clone(),
        opened_by,
    };
    event_log::append(tx, &quiet, context)?;
    tx.execute(
        "DELETE FROM attention_episodes WHERE project = ?1",
        params![project.as_str()],
    )
    .map_err(state::sql(&state::db_path(tx)))?;
    Ok(())
}

/// The occurrence that opened `project`'s episode, while one is open.
fn open_episode_of(conn: &Connection, project: &ProjectSlug) -> Result<Option<String>, StateError> {
    conn.query_row(
        "SELECT opened_by FROM attention_episodes WHERE project = ?1",
        params![project.as_str()],
        |row| row.get(0),
    )
    .optional()
    .map_err(state::sql(&state::db_path(conn)))
}

/// A raise was refused, or could not be recorded.
#[derive(Debug, thiserror::Error)]
pub enum RaiseError {
    #[error("{0}")]
    Project(&'static str),
    #[error(transparent)]
    Configuration(#[from] instrukt_core::config::ConfigError),
    /// The raise named no todo.
    #[error("a raise names the todos it concerns; name at least one active todo of the project")]
    NoTodo,
    /// A named todo is not active work of the raise's project.
    #[error("`{todo}` is not active work of `{project}`; name active todos of `{project}`")]
    NotActive {
        project: ProjectSlug,
        todo: TodoSlug,
    },
    #[error(transparent)]
    Record(#[from] WorkInterfaceError),
    #[error(transparent)]
    EventLog(#[from] EventLogError),
}

impl From<StateError> for RaiseError {
    fn from(error: StateError) -> Self {
        Self::EventLog(error.into())
    }
}

/// An own-only focused grant already identified its object at admission.
/// For other callers a missing checkout permits assignment fallback.
fn raise_project(
    recorded: Option<&(
        instrukt_core::capabilities::Assignment,
        instrukt_core::capabilities::Capabilities,
    )>,
    checkout: impl FnOnce() -> Result<Option<ProjectSlug>, instrukt_core::config::ConfigError>,
) -> Result<ProjectSlug, RaiseError> {
    let assigned = recorded.and_then(|(assignment, _)| assignment.project.as_ref());
    let own = recorded.is_some_and(|(_, caps)| {
        !caps.admits(instrukt_core::capabilities::Action::AttentionRaise, false)
    });
    let selected = if own {
        assigned.cloned()
    } else {
        checkout()?.or_else(|| assigned.cloned())
    };
    selected.ok_or(RaiseError::Project(
        "no project selected for this raise; run it from the project's checkout",
    ))
}

/// A raise and its governed entry concern the same project even if the
/// work record rejects a named todo.
pub struct RaiseTarget<'a> {
    home: &'a Home,
    project: ProjectSlug,
    session: Option<&'a SessionRef>,
}

impl<'a> RaiseTarget<'a> {
    pub fn resolve(
        home: &'a Home,
        cwd: &std::path::Path,
        caller: crate::events::SignalCaller<'a>,
    ) -> Result<Self, RaiseError> {
        let project = raise_project(caller.recorded, || {
            instrukt_core::config::Configuration::load_at(home, cwd)?.project()
        })?;
        Ok(Self {
            home,
            project,
            session: caller.session,
        })
    }

    pub fn project(&self) -> &ProjectSlug {
        &self.project
    }

    pub fn signal(
        self,
        fleet: &dyn FleetRecord,
        todos: &[TodoSlug],
        obligation: &str,
        clock: impl Fn() -> Timestamp,
    ) -> Result<String, RaiseError> {
        let identity = raise(
            self.home,
            fleet,
            &self.project,
            self.session,
            todos,
            obligation,
            clock(),
        )?;
        crate::transport::announce(self.home, clock());
        Ok(identity)
    }
}

/// Raises a condition about `todos` of `project` with the obligation at
/// stake, carried as written, from `caller_session` at `now`
/// (`fleet-attention`, "Raised conditions"). Every named todo must be
/// active work of `project`; the first is the event's subject and the rest
/// are related. Returns the raise's identity.
fn raise(
    home: &Home,
    fleet: &dyn FleetRecord,
    project: &ProjectSlug,
    caller_session: Option<&SessionRef>,
    todos: &[TodoSlug],
    obligation: &str,
    now: Timestamp,
) -> Result<String, RaiseError> {
    let mut named: Vec<TodoSlug> = Vec::with_capacity(todos.len());
    for todo in todos {
        if !named.contains(todo) {
            named.push(todo.clone());
        }
    }
    let Some((subject, related)) = named.split_first() else {
        return Err(RaiseError::NoTodo);
    };
    let caller = caller_session.map(ToString::to_string);
    let at = now.to_string();
    let mut parts = vec![caller.as_deref().unwrap_or(""), at.as_str(), obligation];
    parts.extend(named.iter().map(TodoSlug::as_str));
    let identity = occurrence_id(&parts);
    let context = context(home, now, caller)?;
    let raised = Event::AttentionRaised {
        project: project.clone(),
        todo: subject.clone(),
        related: related.to_vec(),
        obligation: obligation.to_owned(),
        raise: identity.clone(),
    };
    RunnerState::new(home).write(|tx| {
        for todo in &named {
            if !fleet.active_todo(tx, project, todo)? {
                return Err(RaiseError::NotActive {
                    project: project.clone(),
                    todo: todo.clone(),
                });
            }
        }
        let runnable = fleet.runnable_remains(tx, project)?;
        condition(tx, &context, &raised, runnable)?;
        Ok(())
    })?;
    Ok(identity)
}

/// Could not record a canonical-main advance attention condition.
#[derive(Debug, thiserror::Error)]
pub(crate) enum MainAdvancedError {
    #[error(transparent)]
    Record(#[from] WorkInterfaceError),
    #[error(transparent)]
    EventLog(#[from] EventLogError),
}

impl From<StateError> for MainAdvancedError {
    fn from(error: StateError) -> Self {
        Self::EventLog(error.into())
    }
}

/// Appends `runner.attention.main_advanced` for `project` when canonical main
/// fast-forwarded from `previous` to `head` and `project` has at least one
/// active todo carrying an unreleased manual dispatch hold
/// (`fleet-attention`, "Attention conditions"). Returns whether a new
/// occurrence was appended.
pub(crate) fn main_advanced(
    home: &Home,
    state: &RunnerState,
    fleet: &dyn FleetRecord,
    project: &ProjectSlug,
    previous: &CommitSha,
    head: &CommitSha,
    now: Timestamp,
) -> Result<bool, MainAdvancedError> {
    let context = context(home, now, None)?;
    let event = Event::AttentionMainAdvanced {
        project: project.clone(),
        previous: previous.clone(),
        head: head.clone(),
    };
    state.write(|tx| {
        if !fleet.has_manual_hold(tx, project)? {
            return Ok(false);
        }
        let runnable = fleet.runnable_remains(tx, project)?;
        let outcome = condition(tx, &context, &event, runnable)?;
        Ok(outcome == AppendOutcome::Appended)
    })
}

/// The emission context of an attention event appended on this computer at
/// `now`, with the session that caused it when one did.
pub(crate) fn context(
    home: &Home,
    now: Timestamp,
    caller_session: Option<String>,
) -> Result<EmissionContext, EventLogError> {
    Ok(EmissionContext {
        source: instrukt_core::machine::machine_id(home)?.to_string(),
        time: now,
        project_owner: EventHomeOwner::Unresolved,
        caller_session,
    })
}

/// Authoritative ownership classification of a runtime session for
/// `runner.attention.adhoc_turn_ended` (`fleet-attention`).
///
/// Classification fails closed: if any required store cannot be read or an
/// unbound manual standing reservation is in flight for the project or
/// platform, classification returns [`Self::Pending`] so the caller retries
/// instead of risking a false-positive wake on a governed session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionOwnership {
    /// Owned by an instrukt responsibility, runtime binding/generation, todo
    /// binding/claim/task preparer, execution watch, or company conversation.
    Governed,
    /// Ownership cannot be settled yet (for example an unbound manual standing
    /// reservation is in flight or a required store could not be read).
    Pending,
    /// Positively confirmed not governed by any instrukt record on this home.
    AdHoc,
}

/// Whether `config` belongs to a company repository (`company_repository: true`).
pub(crate) fn is_company_repository(config: &Configuration) -> bool {
    config.company_repository_key().is_some()
        || config
            .get(Some("company_repository"), &Env::default())
            .ok()
            .and_then(|value| value.as_bool())
            == Some(true)
}

/// Positively classifies whether `session` is governed by instrukt on `home`
/// for `project` (`fleet-attention`). Checks every runner, standing, work, and
/// company session store and fails closed to [`SessionOwnership::Pending`] on
/// unreadable state or an unbound manual standing reservation.
pub(crate) fn classify_session_ownership(
    home: &Home,
    state: &RunnerState,
    project: &ProjectSlug,
    session: &SessionRef,
    work: Option<&dyn SessionBindings>,
    company: Option<&dyn CompanyPorts>,
    todos_enabled: bool,
) -> SessionOwnership {
    let session_text = session.to_string();
    let project_home = format!("project:{project}");
    let runner_check = state.read(|conn, path| {
        let governed: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM runtime_bindings WHERE session = ?1 OR replaced_session = ?1
                    UNION ALL
                    SELECT 1 FROM runtime_generations WHERE session = ?1 OR replaced_session = ?1
                    UNION ALL
                    SELECT 1 FROM procedure_responsibilities WHERE session = ?1
                    UNION ALL
                    SELECT 1 FROM procedure_generations WHERE session = ?1
                    UNION ALL
                    SELECT 1 FROM manual_standing_reservations
                    WHERE session = ?1 OR json_extract(request, '$.observed_session') = ?1
                    UNION ALL
                    SELECT 1 FROM executions WHERE session = ?1
                    UNION ALL
                    SELECT 1 FROM runtime_inputs WHERE runtime = ?2 AND session = ?3
                )",
                params![session_text, session.runtime.as_str(), session.id.as_str()],
                |row| row.get(0),
            )
            .map_err(state::sql(path))?;
        if governed {
            return Ok(SessionOwnership::Governed);
        }
        // An unbound manual standing reservation has no native session id yet
        // until `bind_manual` runs; defer ambiguous candidates until it binds
        // or confirms no-start so a fast first turn never wakes as ad hoc.
        let pending_manual: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM manual_standing_reservations
                    WHERE session IS NULL
                      AND retry_allowed = 0
                      AND no_start_reason IS NULL
                      AND (home = ?1 OR home = 'platform')
                )",
                params![project_home],
                |row| row.get(0),
            )
            .map_err(state::sql(path))?;
        if pending_manual {
            return Ok(SessionOwnership::Pending);
        }
        Ok(SessionOwnership::AdHoc)
    });
    match runner_check {
        Ok(Some(SessionOwnership::Governed)) => return SessionOwnership::Governed,
        Ok(Some(SessionOwnership::Pending)) => return SessionOwnership::Pending,
        Ok(Some(SessionOwnership::AdHoc)) | Ok(None) => {}
        Err(error) => {
            tracing::warn!(
                event = "adhoc_turn_ownership_state_unread",
                %project,
                %session,
                %error
            );
            return SessionOwnership::Pending;
        }
    }

    match work {
        Some(bindings) => match bindings.owns_session(session) {
            Ok(true) => return SessionOwnership::Governed,
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(
                    event = "adhoc_turn_ownership_work_unread",
                    %project,
                    %session,
                    %error
                );
                return SessionOwnership::Pending;
            }
        },
        None if todos_enabled => return SessionOwnership::Pending,
        None => {}
    }

    if let Some(company) = company {
        match company.owns_session(home, session) {
            Ok(true) => return SessionOwnership::Governed,
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(
                    event = "adhoc_turn_ownership_company_unread",
                    %project,
                    %session,
                    %error
                );
                return SessionOwnership::Pending;
            }
        }
    }

    SessionOwnership::AdHoc
}

/// Whether this computer is the authoritative home of `project` for ad hoc
/// turn-ending attention (`build-computers`, "Taking part"). Uses work's
/// `project_keeper` when wired so a build computer that is itself the project's
/// home before its first todo is admitted; returns `Err` when home cannot be
/// decided yet so the caller retains the turn as `Pending`.
fn serves_project_as_home(
    home: &Home,
    build_computer: bool,
    project: &ProjectSlug,
    work: Option<&dyn SessionBindings>,
) -> Result<bool, String> {
    use instrukt_core::todo_lists::Keeper;
    if let Some(bindings) = work {
        return match bindings.project_keeper(project) {
            Ok(Keeper::Here) => Ok(true),
            Ok(Keeper::At(_)) => Ok(false),
            Err(error) => Err(error.to_string()),
        };
    }
    if !build_computer {
        return Ok(true);
    }
    match instrukt_core::todo_lists::known(home, project).map_err(|e| e.to_string())? {
        Some(Keeper::Here) => Ok(true),
        Some(Keeper::At(_)) => Ok(false),
        None => {
            if instrukt_core::todo_lists::has_todos(home, project).map_err(|e| e.to_string())? {
                Ok(true)
            } else {
                Err(format!(
                    "home of `{project}` is undecided without work port"
                ))
            }
        }
    }
}

/// Verifies project home authority and session ownership on `home`, then
/// appends and announces `runner.attention.adhoc_turn_ended` for an eligible
/// ad hoc turn ending (`fleet-attention`).
///
/// `computer` is always the originating computer's verified [`MachineId`]
/// (this computer's own identity for local observations, or the vouched peer
/// sender for remote observations).
pub(crate) fn record_adhoc_turn_ended(
    home: &Home,
    computer: MachineId,
    notice: &AdhocTurnNotice,
    wiring: &RunnerWiring,
    now: Timestamp,
) -> AdhocTurnReply {
    match home_owner(home) {
        Ok(HomeOwner::Operator) => {}
        Ok(HomeOwner::Company(_)) => {
            return AdhocTurnReply::Refused {
                reason: "company environments do not emit ad hoc turn-ending attention".into(),
            };
        }
        Err(error) => {
            tracing::warn!(event = "adhoc_turn_home_owner_unread", %error);
            return AdhocTurnReply::Pending;
        }
    }
    if let Some(company) = wiring.company.as_deref()
        && matches!(company.history_scope(home), Ok(HistoryScope::Company(_)))
    {
        return AdhocTurnReply::Refused {
            reason: "company environments do not emit ad hoc turn-ending attention".into(),
        };
    }
    let global = match Configuration::load_global(home) {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(event = "adhoc_turn_global_config_unread", %error);
            return AdhocTurnReply::Pending;
        }
    };
    if global.installation_guest().unwrap_or(true) {
        return AdhocTurnReply::Refused {
            reason: "company guest environments do not emit ad hoc turn-ending attention".into(),
        };
    }

    let published = match PublishedRecord::load(home, &notice.project) {
        Ok(Some(record)) => record,
        Ok(None) => {
            return AdhocTurnReply::Refused {
                reason: format!(
                    "project `{}` is not published on this computer",
                    notice.project
                ),
            };
        }
        Err(error) => {
            tracing::warn!(
                event = "adhoc_turn_published_unread",
                project = %notice.project,
                %error
            );
            return AdhocTurnReply::Pending;
        }
    };
    let config = match Configuration::load(home, Some(&published.checkout)) {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(
                event = "adhoc_turn_project_config_unread",
                project = %notice.project,
                %error
            );
            return AdhocTurnReply::Pending;
        }
    };
    if is_company_repository(&config) {
        return AdhocTurnReply::Refused {
            reason: format!(
                "company repository `{}` does not emit ad hoc turn-ending attention",
                notice.project
            ),
        };
    }
    let build_computer = config.runner_build_computer().unwrap_or(true);
    match serves_project_as_home(
        home,
        build_computer,
        &notice.project,
        wiring.work.as_ref().map(|w| w.bindings.as_ref()),
    ) {
        Ok(true) => {}
        Ok(false) => {
            return AdhocTurnReply::Refused {
                reason: format!("this computer does not serve `{}` as home", notice.project),
            };
        }
        Err(error) => {
            tracing::warn!(
                event = "adhoc_turn_keeper_unread",
                project = %notice.project,
                %error
            );
            return AdhocTurnReply::Pending;
        }
    }

    let todos_enabled = match module_enabled(home, Some(&published.checkout), Module::Todos) {
        Ok(enabled) => enabled,
        Err(error) => {
            tracing::warn!(
                event = "adhoc_turn_todos_switch_unread",
                project = %notice.project,
                %error
            );
            return AdhocTurnReply::Pending;
        }
    };
    let state = RunnerState::new(home);
    match classify_session_ownership(
        home,
        &state,
        &notice.project,
        &notice.session,
        wiring.work.as_ref().map(|w| w.bindings.as_ref()),
        wiring.company.as_deref(),
        todos_enabled,
    ) {
        SessionOwnership::Governed => return AdhocTurnReply::Governed,
        SessionOwnership::Pending => return AdhocTurnReply::Pending,
        SessionOwnership::AdHoc => {}
    }

    let event = Event::AttentionAdhocTurnEnded {
        project: notice.project.clone(),
        computer,
        environment: notice.environment.clone(),
        computer_name: notice.computer_name.clone(),
        session: notice.session.clone(),
        turn: notice.turn.clone(),
    };
    let emission = match context(home, now, None) {
        Ok(emission) => emission,
        Err(error) => {
            tracing::warn!(
                event = "adhoc_turn_emission_context_failed",
                project = %notice.project,
                session = %notice.session,
                %error
            );
            return AdhocTurnReply::Pending;
        }
    };
    let outcome = state.write(|tx| -> Result<AppendOutcome, MainAdvancedError> {
        let runnable = match wiring.work.as_ref() {
            Some(work) if todos_enabled => work.fleet.runnable_remains(tx, &notice.project)?,
            _ => false,
        };
        Ok(condition(tx, &emission, &event, runnable)?)
    });
    match outcome {
        Ok(AppendOutcome::Appended) => {
            crate::transport::announce(home, now);
            AdhocTurnReply::Accepted
        }
        Ok(AppendOutcome::AlreadyLogged) => AdhocTurnReply::Duplicate,
        Err(error) => {
            tracing::warn!(
                event = "adhoc_turn_append_failed",
                project = %notice.project,
                session = %notice.session,
                %error
            );
            AdhocTurnReply::Pending
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test: failed setup fails the test")]

    use instrukt_core::capabilities::{Action, Assignment, Capabilities, Grant, RoleClass, Scope};
    use instrukt_core::state_db::StateDb;

    use super::*;
    use crate::state::RunnerState;

    fn slug(name: &str) -> ProjectSlug {
        ProjectSlug::parse(name).unwrap()
    }

    fn assigned(project: Option<&str>) -> Assignment {
        Assignment {
            worker: false,
            role: RoleName::parse("sdlc-coordinator").unwrap(),
            project: project.map(slug),
            procedure: None,
            todo: None,
            workspace: None,
            key: "standing".into(),
            platform: false,
            company: None,
            dispatcher: None,
        }
    }

    fn target(
        project: Option<&str>,
        checkout: Option<&str>,
        class: RoleClass,
        scope: Scope,
    ) -> Result<ProjectSlug, RaiseError> {
        let recorded = (
            assigned(project),
            Capabilities {
                role: "raiser".into(),
                class,
                grants: [Grant {
                    action: Action::AttentionRaise,
                    scope,
                }]
                .into(),
            },
        );
        raise_project(Some(&recorded), || Ok(checkout.map(slug)))
    }

    #[test]
    fn a_standing_assignment_can_raise_in_another_checkout() {
        assert_eq!(
            target(Some("demo"), Some("other"), RoleClass::Standing, Scope::Own).unwrap(),
            slug("other")
        );
    }

    #[test]
    fn a_projectless_agent_can_raise_in_the_checkout() {
        assert_eq!(
            target(None, Some("demo"), RoleClass::Agent, Scope::Own).unwrap(),
            slug("demo")
        );
    }

    #[test]
    fn unassigned_callers_raise_in_the_checkout() {
        assert_eq!(
            raise_project(None, || Ok(Some(slug("demo")))).unwrap(),
            slug("demo")
        );
    }

    #[test]
    fn a_raise_without_any_project_is_refused() {
        assert!(matches!(
            raise_project(None, || Ok(None)),
            Err(RaiseError::Project(_))
        ));
    }

    #[test]
    fn a_focused_own_grant_stays_in_its_project() {
        assert_eq!(
            target(Some("demo"), Some("other"), RoleClass::Focused, Scope::Own).unwrap(),
            slug("demo")
        );
    }

    #[test]
    fn a_focused_any_grant_can_use_the_checkout() {
        assert_eq!(
            target(Some("demo"), Some("other"), RoleClass::Focused, Scope::Any).unwrap(),
            slug("other")
        );
    }

    #[test]
    fn outside_a_project_the_assignment_supplies_the_target() {
        assert_eq!(
            target(Some("demo"), None, RoleClass::Agent, Scope::Any).unwrap(),
            slug("demo")
        );
    }

    fn home() -> (tempfile::TempDir, Home) {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        drop(StateDb::open(&home).unwrap());
        (dir, home)
    }

    fn now() -> Timestamp {
        "2026-11-25T12:00:00Z".parse().unwrap()
    }

    fn hold(source: AttentionHoldSource, at: &str) -> HoldFact {
        HoldFact {
            source,
            reason: "waiting".into(),
            placed_at: at.parse().unwrap(),
        }
    }

    fn change(todo: &str) -> RecordChange {
        RecordChange {
            project: ProjectSlug::parse("demo").unwrap(),
            todo: TodoSlug::parse(todo).unwrap(),
            todo_id: identity('a'),
            hold_before: None,
            hold_after: None,
            left_active: false,
            failed_attempt: None,
            runnable_remains: true,
        }
    }

    /// A todo identity spelled with `digit` throughout.
    fn identity(digit: char) -> TodoId {
        TodoId::parse(&digit.to_string().repeat(32)).unwrap()
    }

    /// `builder`'s second attempt failing on `demo`'s todo `reused` with
    /// identity `todo_id`, appended in a transaction of its own.
    fn second_failure(home: &Home, todo_id: TodoId) -> AppendOutcome {
        let failing = Event::AttentionAttemptsFailing {
            project: ProjectSlug::parse("demo").unwrap(),
            todo: TodoSlug::parse("reused").unwrap(),
            todo_id,
            role: RoleName::parse("builder").unwrap(),
            attempt: 2,
            reason: "crashed".into(),
        };
        let context = context(home, now(), None).unwrap();
        RunnerState::new(home)
            .write(|tx| condition(tx, &context, &failing, true))
            .unwrap()
    }

    fn failed(attempt: u64, earlier_failures: usize) -> Option<FailedAttempt> {
        Some(FailedAttempt {
            role: RoleName::parse("builder").unwrap(),
            attempt,
            reason: "crashed".into(),
            earlier_failures,
        })
    }

    /// Records `change` in a transaction of its own.
    fn apply(home: &Home, change: &RecordChange) {
        RunnerState::new(home)
            .write(|tx| record(tx, home, now(), change))
            .unwrap();
    }

    /// The logged event names, oldest first.
    fn logged(home: &Home) -> Vec<String> {
        RunnerState::new(home)
            .read(|conn, path| {
                let mut statement = conn
                    .prepare("SELECT name FROM events ORDER BY seq")
                    .map_err(state::sql(path))?;
                statement
                    .query_map([], |row| row.get(0))
                    .map_err(state::sql(path))?
                    .collect::<Result<Vec<String>, _>>()
                    .map_err(state::sql(path))
            })
            .unwrap()
            .unwrap_or_default()
    }

    fn episode(home: &Home) -> Option<String> {
        RunnerState::new(home)
            .read(|conn, _| open_episode_of(conn, &ProjectSlug::parse("demo").unwrap()))
            .unwrap()
            .flatten()
    }

    fn names(events: &[Event]) -> Vec<String> {
        events.iter().map(|event| event.name().to_owned()).collect()
    }

    fn placed() -> Event {
        Event::AttentionHoldPlaced {
            project: ProjectSlug::parse("demo").unwrap(),
            todo: TodoSlug::parse("a").unwrap(),
            source: AttentionHoldSource::Manual,
            reason: "waiting".into(),
            placed_at: "2026-11-25T11:00:00Z".parse().unwrap(),
        }
    }

    fn released() -> Event {
        Event::AttentionHoldReleased {
            project: ProjectSlug::parse("demo").unwrap(),
            todo: TodoSlug::parse("a").unwrap(),
            source: AttentionHoldSource::Manual,
            placed_at: "2026-11-25T11:00:00Z".parse().unwrap(),
        }
    }

    fn quiet() -> Event {
        Event::AttentionFleetQuiet {
            project: ProjectSlug::parse("demo").unwrap(),
            todo: TodoSlug::parse("a").unwrap(),
            opened_by: String::new(),
        }
    }

    #[test]
    fn a_placed_hold_opens_the_episode_while_other_work_runs() {
        let (_dir, home) = home();
        apply(
            &home,
            &RecordChange {
                hold_after: Some(hold(AttentionHoldSource::Manual, "2026-11-25T11:00:00Z")),
                ..change("a")
            },
        );
        assert_eq!(logged(&home), names(&[placed()]));
        assert_eq!(episode(&home), Some(placed().occurrence_id()));
    }

    #[test]
    fn a_replaced_hold_is_released_and_placed_and_an_unchanged_one_is_neither() {
        let (_dir, home) = home();
        let first = hold(AttentionHoldSource::Manual, "2026-11-25T11:00:00Z");
        let second = hold(AttentionHoldSource::Automatic, "2026-11-25T11:30:00Z");
        apply(
            &home,
            &RecordChange {
                hold_before: Some(first.clone()),
                hold_after: Some(first.clone()),
                ..change("a")
            },
        );
        assert!(logged(&home).is_empty());
        apply(
            &home,
            &RecordChange {
                hold_before: Some(first),
                hold_after: Some(second),
                ..change("a")
            },
        );
        assert_eq!(logged(&home), names(&[released(), placed()]));
    }

    #[test]
    fn a_first_failure_is_no_condition_and_a_repeated_one_is() {
        let (_dir, home) = home();
        apply(
            &home,
            &RecordChange {
                failed_attempt: failed(1, 0),
                ..change("a")
            },
        );
        assert!(logged(&home).is_empty());
        apply(
            &home,
            &RecordChange {
                failed_attempt: failed(2, 1),
                ..change("a")
            },
        );
        assert_eq!(logged(&home), ["runner.attention.attempts_failing"]);
    }

    #[test]
    fn a_condition_with_nothing_left_runnable_opens_no_episode() {
        let (_dir, home) = home();
        apply(
            &home,
            &RecordChange {
                hold_after: Some(hold(AttentionHoldSource::Manual, "2026-11-25T11:00:00Z")),
                runnable_remains: false,
                ..change("a")
            },
        );
        assert_eq!(logged(&home), names(&[placed()]));
        assert_eq!(episode(&home), None);
    }

    #[test]
    fn the_last_runnable_todo_leaving_ends_the_open_episode_once() {
        let (_dir, home) = home();
        apply(
            &home,
            &RecordChange {
                hold_after: Some(hold(AttentionHoldSource::Manual, "2026-11-25T11:00:00Z")),
                ..change("a")
            },
        );
        let leaving = RecordChange {
            left_active: true,
            runnable_remains: false,
            ..change("b")
        };
        apply(&home, &leaving);
        apply(&home, &leaving);
        assert_eq!(logged(&home), names(&[placed(), quiet()]));
        assert_eq!(episode(&home), None);
    }

    #[test]
    fn work_leaving_with_no_episode_open_appends_nothing() {
        let (_dir, home) = home();
        apply(
            &home,
            &RecordChange {
                left_active: true,
                runnable_remains: false,
                ..change("a")
            },
        );
        assert!(logged(&home).is_empty());
    }

    #[test]
    fn replaying_the_same_facts_appends_nothing_new() {
        let (_dir, home) = home();
        let repeated = RecordChange {
            failed_attempt: failed(2, 1),
            ..change("a")
        };
        apply(&home, &repeated);
        let opened = episode(&home);
        apply(&home, &repeated);
        assert_eq!(logged(&home), ["runner.attention.attempts_failing"]);
        assert_eq!(episode(&home), opened);
    }

    #[test]
    fn todos_reusing_a_slug_each_append_their_own_repeated_failure() {
        let (_dir, home) = home();
        let outcomes = (
            second_failure(&home, identity('a')),
            second_failure(&home, identity('b')),
        );
        assert_eq!(outcomes, (AppendOutcome::Appended, AppendOutcome::Appended));
        assert_eq!(logged(&home).len(), 2);
    }

    #[test]
    fn a_replayed_failure_of_one_todo_identity_is_already_logged() {
        let (_dir, home) = home();
        second_failure(&home, identity('a'));
        assert_eq!(
            second_failure(&home, identity('a')),
            AppendOutcome::AlreadyLogged
        );
    }

    /// Work's answer: `demo` has these active todos and runnable work.
    struct Active(&'static [&'static str]);

    impl FleetRecord for Active {
        fn runnable_remains(
            &self,
            _: &Transaction<'_>,
            _: &ProjectSlug,
        ) -> Result<bool, WorkInterfaceError> {
            Ok(true)
        }

        fn active_todo(
            &self,
            _: &Transaction<'_>,
            project: &ProjectSlug,
            todo: &TodoSlug,
        ) -> Result<bool, WorkInterfaceError> {
            Ok(project.as_str() == "demo" && self.0.contains(&todo.as_str()))
        }

        fn has_manual_hold(
            &self,
            _: &Transaction<'_>,
            _: &ProjectSlug,
        ) -> Result<bool, WorkInterfaceError> {
            Ok(false)
        }
    }

    fn slugs(names: &[&str]) -> Vec<TodoSlug> {
        names
            .iter()
            .map(|name| TodoSlug::parse(name).unwrap())
            .collect()
    }

    fn raised(home: &Home, todos: &[&str]) -> Result<String, RaiseError> {
        raise(
            home,
            &Active(&["a", "b"]),
            &ProjectSlug::parse("demo").unwrap(),
            Some(&SessionRef::parse("t3:raiser").unwrap()),
            &slugs(todos),
            "the two converge",
            now(),
        )
    }

    #[test]
    fn a_raise_naming_a_todo_outside_the_projects_active_work_is_refused_unrecorded() {
        let (_dir, home) = home();
        let refused = raised(&home, &["a", "elsewhere"]);
        assert!(matches!(
            refused,
            Err(RaiseError::NotActive { todo, .. }) if todo.as_str() == "elsewhere"
        ));
        assert!(logged(&home).is_empty());
        assert_eq!(episode(&home), None);
    }

    #[test]
    fn a_raise_naming_no_todo_is_refused() {
        let (_dir, home) = home();
        assert!(matches!(raised(&home, &[]), Err(RaiseError::NoTodo)));
    }

    #[test]
    fn an_admitted_raise_is_one_event_about_its_first_todo_from_its_session() {
        let (_dir, home) = home();
        let identity = raised(&home, &["b", "a", "b"]).unwrap();
        let envelope: serde_json::Value = RunnerState::new(&home)
            .read(|conn, path| {
                conn.query_row("SELECT envelope FROM events", [], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(state::sql(path))
            })
            .unwrap()
            .map(|text| serde_json::from_str(&text).unwrap())
            .unwrap();
        assert_eq!(envelope["subject"], "todo:b");
        assert_eq!(
            envelope["related"],
            serde_json::json!(["todo:a", "session:t3:raiser"])
        );
        assert_eq!(envelope["data"]["raise"], identity.as_str());
        assert!(episode(&home).is_some());
    }

    #[test]
    fn session_ownership_excludes_every_governed_table_and_defers_pending_manual_reservations() {
        let (_dir, home) = home();
        let state = RunnerState::new(&home);
        let project = slug("demo");
        let adhoc = SessionRef::parse("t3:adhoc-session").unwrap();

        // Empty DB with todos disabled: positively ad hoc.
        assert_eq!(
            classify_session_ownership(&home, &state, &project, &adhoc, None, None, false),
            SessionOwnership::AdHoc
        );
        // When todos are enabled without a work port: fail closed as Pending.
        assert_eq!(
            classify_session_ownership(&home, &state, &project, &adhoc, None, None, true),
            SessionOwnership::Pending
        );

        let governed = |name: &str| SessionRef::parse(&format!("t3:{name}")).unwrap();

        state
            .write(|tx| -> Result<(), StateError> {
                let path = state::db_path(tx);
                // 1. runtime_bindings (including accepted=0 pre-acceptance & replaced_session)
                tx.execute(
                    "INSERT INTO runtime_bindings (runtime, semantic_key, kind, project, subject, session, checkout, accepted, replaced_session)
                     VALUES ('t3', 'k:pre', 'todo', 'demo', 'todo-1', 't3:pre-accepted', '/tmp/p', 0, 't3:replaced-binding')",
                    [],
                )
                .map_err(state::sql(&path))?;
                // 2. runtime_generations
                tx.execute(
                    "INSERT INTO runtime_generations (runtime, semantic_key, generation, session, accepted, replaced_session)
                     VALUES ('t3', 'k:gen', 1, 't3:gen-session', 1, 't3:gen-replaced')",
                    [],
                )
                .map_err(state::sql(&path))?;
                // 3. procedure_responsibilities
                tx.execute(
                    "INSERT INTO procedure_responsibilities (responsibility, procedure, exact_home, generation, semantic_key, checkout, declaration, request, session)
                     VALUES ('resp-1', 'sdlc/procedure/lifecycle/coordinate', 'project:demo', 1, 'k:coord', '/tmp/p', '{}', '{}', 't3:coordinator')",
                    [],
                )
                .map_err(state::sql(&path))?;
                // 4. procedure_generations
                tx.execute(
                    "INSERT INTO procedure_generations (responsibility, generation, semantic_key, session, declaration, request, terminal)
                     VALUES ('resp-1', 0, 'k:coord:0', 't3:old-coordinator', '{}', '{}', 'rolled')",
                    [],
                )
                .map_err(state::sql(&path))?;
                // 5. manual_standing_reservations (bound & observed_session)
                tx.execute(
                    "INSERT INTO manual_standing_reservations (responsibility, token, caller, home, declaration, request, session)
                     VALUES ('resp-bound', 'tok-1', 't3:caller', 'project:demo', '{}', '{}', 't3:manual-bound')",
                    [],
                )
                .map_err(state::sql(&path))?;
                tx.execute(
                    "INSERT INTO manual_standing_reservations (responsibility, token, caller, home, declaration, request, session, retry_allowed, no_start_reason)
                     VALUES ('resp-obs', 'tok-2', 't3:caller', 'project:demo', '{}', '{\"observed_session\":\"t3:manual-observed\"}', NULL, 1, 'aborted')",
                    [],
                )
                .map_err(state::sql(&path))?;
                // 6. executions
                tx.execute(
                    "INSERT INTO executions (project, todo_id, role, session, workflow_state, recovery_sent, anomaly_raised)
                     VALUES ('demo', 'todo-1', 'todo-owner', 't3:exec-session', 'active', 0, 0)",
                    [],
                )
                .map_err(state::sql(&path))?;
                // 7. runtime_inputs
                tx.execute(
                    "INSERT INTO runtime_inputs (runtime, session, input_id, intent, content, state, kind, arrived_at)
                     VALUES ('t3', 'queued-input', 'in-1', 'asap', 'hi', 'pending', 'standing', '2026-11-25T12:00:00Z')",
                    [],
                )
                .map_err(state::sql(&path))?;
                Ok(())
            })
            .unwrap();

        for name in [
            "pre-accepted",
            "replaced-binding",
            "gen-session",
            "gen-replaced",
            "coordinator",
            "old-coordinator",
            "manual-bound",
            "manual-observed",
            "exec-session",
            "queued-input",
        ] {
            assert_eq!(
                classify_session_ownership(
                    &home,
                    &state,
                    &project,
                    &governed(name),
                    None,
                    None,
                    false
                ),
                SessionOwnership::Governed,
                "expected {name} to be classified as Governed"
            );
        }

        // Company conversation ownership is resolved strictly through CompanyPorts::owns_session.
        let company = crate::test_doubles::FakeCompanyPorts::new()
            .with_owned_session(governed("company-conv"));
        assert_eq!(
            classify_session_ownership(
                &home,
                &state,
                &project,
                &governed("company-conv"),
                None,
                Some(&company),
                false
            ),
            SessionOwnership::Governed
        );
        assert_eq!(
            classify_session_ownership(
                &home,
                &state,
                &project,
                &adhoc,
                None,
                Some(&company),
                false
            ),
            SessionOwnership::AdHoc
        );
        let unreadable_company =
            crate::test_doubles::FakeCompanyPorts::new().with_failing_owns_session("store unread");
        assert_eq!(
            classify_session_ownership(
                &home,
                &state,
                &project,
                &adhoc,
                None,
                Some(&unreadable_company),
                false
            ),
            SessionOwnership::Pending
        );

        // Unrelated ad hoc thread is still AdHoc while manual reservation has retry_allowed=1.
        assert_eq!(
            classify_session_ownership(&home, &state, &project, &adhoc, None, None, false),
            SessionOwnership::AdHoc
        );

        // Live unbound manual reservation (session IS NULL, retry_allowed=0, no_start_reason IS NULL)
        // defers ambiguous threads until bound.
        state
            .write(|tx| -> Result<(), StateError> {
                tx.execute(
                    "INSERT INTO manual_standing_reservations (responsibility, token, caller, home, declaration, request, session, retry_allowed, no_start_reason)
                     VALUES ('resp-live', 'tok-3', 't3:caller', 'project:demo', '{}', '{}', NULL, 0, NULL)",
                    [],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            classify_session_ownership(&home, &state, &project, &adhoc, None, None, false),
            SessionOwnership::Pending
        );

        // Once bound, the bound session is Governed and the ad hoc thread resolves back to AdHoc.
        state
            .write(|tx| -> Result<(), StateError> {
                tx.execute(
                    "UPDATE manual_standing_reservations SET session = 't3:newly-bound' WHERE responsibility = 'resp-live'",
                    [],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            classify_session_ownership(
                &home,
                &state,
                &project,
                &governed("newly-bound"),
                None,
                None,
                false
            ),
            SessionOwnership::Governed
        );
        assert_eq!(
            classify_session_ownership(&home, &state, &project, &adhoc, None, None, false),
            SessionOwnership::AdHoc
        );
    }

    #[test]
    fn record_adhoc_turn_ended_deduplicates_and_respects_company_repos_and_episodes() {
        let (_dir, home) = home();
        let checkout = _dir.path().join("demo");
        instrukt_core::fsx::create_dir_all(&checkout).unwrap();
        instrukt_core::fsx::write(
            home.global_config(),
            format!(
                "schema_version: {}\n",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        instrukt_core::fsx::write(
            checkout.join("instrukt.yaml"),
            format!(
                "schema_version: {}\nproject: demo\nmodules: {{todos: false}}\n",
                instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let write_published = |slug: &ProjectSlug, path: &std::path::Path| {
            let dir = home.publication_state_dir();
            instrukt_core::fsx::create_dir_all(&dir).unwrap();
            let record = PublishedRecord {
                project: slug.clone(),
                commit: CommitSha::parse(&"a".repeat(40)).unwrap(),
                checkout: path.to_path_buf(),
                remote: None,
            };
            instrukt_core::fsx::write(
                dir.join(format!("{slug}.yaml")),
                serde_yaml_ng::to_string(&record).unwrap().as_bytes(),
            )
            .unwrap();
        };
        let project = slug("demo");
        write_published(&project, &checkout);

        let notice = AdhocTurnNotice {
            project: project.clone(),
            environment: Some("env-local".into()),
            computer_name: Some("dev".into()),
            session: SessionRef::parse("t3:adhoc-1").unwrap(),
            turn: instrukt_core::ids::RunId::parse("run-1").unwrap(),
        };
        let computer = MachineId::parse("aaaaaaaaaaaaaaaa").unwrap();
        let wiring = RunnerWiring::default();

        assert_eq!(
            record_adhoc_turn_ended(&home, computer.clone(), &notice, &wiring, now()),
            AdhocTurnReply::Accepted
        );
        // Same (project, computer, session, turn) deduplicates cleanly.
        assert_eq!(
            record_adhoc_turn_ended(&home, computer.clone(), &notice, &wiring, now()),
            AdhocTurnReply::Duplicate
        );
        assert_eq!(logged(&home), ["runner.attention.adhoc_turn_ended"]);
        // With no runnable todos, no attention episode opens.
        assert_eq!(episode(&home), None);

        // Company repositories are refused and emit nothing.
        let company_checkout = _dir.path().join("company-acme");
        instrukt_core::fsx::create_dir_all(&company_checkout).unwrap();
        instrukt_core::fsx::write(
            company_checkout.join("instrukt.yaml"),
            format!(
                "schema_version: {}\nproject: company-acme\ncompany_repository: true\ncompany_name: Acme\nmodules: {{todos: false}}\n",
                instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let company_slug = slug("company-acme");
        write_published(&company_slug, &company_checkout);
        let company_notice = AdhocTurnNotice {
            project: company_slug,
            ..notice
        };
        assert!(matches!(
            record_adhoc_turn_ended(&home, computer, &company_notice, &wiring, now()),
            AdhocTurnReply::Refused { .. }
        ));
        assert_eq!(logged(&home), ["runner.attention.adhoc_turn_ended"]);
    }

    #[test]
    fn build_computer_as_project_home_is_admitted_before_first_todo_and_undecided_stays_pending() {
        use instrukt_core::todo_lists::Keeper;

        struct StubKeeper(Result<Keeper, &'static str>);
        impl SessionBindings for StubKeeper {
            fn release_unstarted(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &TodoSlug,
                _: &str,
            ) -> Result<(), WorkInterfaceError> {
                unreachable!()
            }
            fn reserve_dispatch(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &TodoSlug,
                _: &RoleName,
                _: &crate::interfaces::Lane,
            ) -> Result<crate::interfaces::DispatchReservation, WorkInterfaceError> {
                unreachable!()
            }
            fn session_binding(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &TodoSlug,
                _: &RoleName,
            ) -> Result<Option<crate::interfaces::SessionBinding>, WorkInterfaceError> {
                unreachable!()
            }
            fn session_owner(
                &self,
                _: &SessionRef,
            ) -> Result<Option<crate::interfaces::SessionOwner>, WorkInterfaceError> {
                unreachable!()
            }
            fn role_sessions(
                &self,
            ) -> Result<Vec<crate::interfaces::RoleSession>, WorkInterfaceError> {
                unreachable!()
            }
            fn check_dispatch_replacement(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &str,
                _: &SessionRef,
            ) -> Result<(), WorkInterfaceError> {
                unreachable!()
            }
            fn replace_dispatch(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &crate::interfaces::SessionBinding,
                _: &SessionRef,
                _: &mut dyn FnMut(&Transaction<'_>) -> Result<(), StateError>,
            ) -> Result<(), WorkInterfaceError> {
                unreachable!()
            }
            fn record_dispatch(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &TodoSlug,
                _: &crate::interfaces::AcceptedDispatch,
            ) -> Result<(), WorkInterfaceError> {
                unreachable!()
            }
            fn reserve_task_run(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &TodoSlug,
                _: &crate::interfaces::TaskRunReservationRequest,
            ) -> Result<crate::interfaces::ReservedTaskRun, WorkInterfaceError> {
                unreachable!()
            }
            fn cancel_unsent_task_run(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &TodoSlug,
                _: &str,
                _: &str,
            ) -> Result<bool, WorkInterfaceError> {
                unreachable!()
            }
            fn active_task_bindings(
                &self,
                _: &crate::interfaces::ProjectRef,
            ) -> Result<Vec<crate::interfaces::ActiveTaskBinding>, WorkInterfaceError> {
                unreachable!()
            }
            fn active_session_binding(
                &self,
                _: &crate::interfaces::ProjectRef,
                _: &TodoSlug,
                _: &SessionRef,
            ) -> Result<Option<crate::interfaces::ActiveSessionBinding>, WorkInterfaceError>
            {
                unreachable!()
            }
            fn owns_session(&self, _: &SessionRef) -> Result<bool, WorkInterfaceError> {
                Ok(false)
            }
            fn project_keeper(&self, _: &ProjectSlug) -> Result<Keeper, WorkInterfaceError> {
                match &self.0 {
                    Ok(keeper) => Ok(keeper.clone()),
                    Err(reason) => Err(WorkInterfaceError::Refused {
                        reason: (*reason).into(),
                    }),
                }
            }
        }

        let (_dir, home) = home();
        let project = slug("demo");
        // Build computer with no todos and no remembered keeper row:
        // when Work::keeper answers Here, this computer serves the project as home.
        assert_eq!(
            serves_project_as_home(&home, true, &project, Some(&StubKeeper(Ok(Keeper::Here)))),
            Ok(true)
        );
        // When Work::keeper answers At(other), this computer does not serve it.
        let other = MachineId::parse("bbbbbbbbbbbbbbbb").unwrap();
        assert_eq!(
            serves_project_as_home(
                &home,
                true,
                &project,
                Some(&StubKeeper(Ok(Keeper::At(other))))
            ),
            Ok(false)
        );
        // When Work::keeper cannot decide (home unreachable), stays Pending (Err), never Refused.
        assert!(
            serves_project_as_home(
                &home,
                true,
                &project,
                Some(&StubKeeper(Err("home computer unreachable")))
            )
            .is_err()
        );
        // Without a work port on a build computer with no todos or remembered keeper, undecided.
        assert!(serves_project_as_home(&home, true, &project, None).is_err());
    }
}
