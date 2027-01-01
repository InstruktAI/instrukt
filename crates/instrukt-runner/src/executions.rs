//! Recovery of dispatched executions (`session-continuity`, "Five-state
//! status contract"): a step is done only when the work record carries its
//! evidence. The runner keeps each execution it dispatched in the state
//! database's `executions` table while its session holds the todo's
//! execution claim: the execution ends when work offers the todo for
//! pickup again, when no lane is owed, or when workflow's assignment names
//! another holder or none. While the execution lasts, each tick observes
//! it:
//!
//! - the workflow state moved on since the last look: the session is
//!   making progress; its recovery starts afresh;
//! - the todo is held (whether its hold waits on a person or on a condition)
//!   or waits on a person (a person-wait hold, or an approval gate that waits
//!   for a human): the next evidence is not the session's to produce, so this
//!   observation sends no recovery input and reports no stopped execution;
//!   a `Gone` session with an eligible keyed assignment still takes the
//!   succession below, which is decided first;
//! - a role attempt of the todo is live: the session waits for the helper
//!   it started, whose ending reaches it through the runtime, and is left
//!   alone as in a hold or person wait;
//! - the session is `running` or `needs-input`: it is working or waiting
//!   in its own thread;
//! - its status cannot be observed: retried next tick, never an anomaly;
//! - a present thread ended without progress: send one recovery message; a
//!   repeated ending without evidence is an anomaly;
//! - native terminal presence with an eligible keyed assignment: the common
//!   binding owner starts a successor and moves the work claim atomically.
//!
//! The same transaction that saves a tick's observations appends their
//! fleet-attention conditions (`fleet-attention`, "Attention conditions"):
//! an execution newly reported as stopped, and a session that begins a wait
//! for input while its todo is neither held nor waiting on a person. Each
//! session's waits on a todo are numbered in `input_waits`, which outlives
//! the claim.

use instrukt_core::config::Configuration;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoSlug};
use serde::{Deserialize, Serialize};

use crate::absence::{Absence, Seen};
use crate::anomaly;
use crate::build_computers::BuildComputers;
use crate::events::{EmissionContext, Event, EventLogError, StalledCause};
use crate::fleet_attention;
use crate::interfaces::{
    FleetRecord, PickupCandidate, ProjectRef, WorkInterfaceError, WorkflowAssignments,
};
use crate::sessions::{Observation, SessionState, Sessions, SessionsError};
use crate::state::{self, RunnerState, StateError};
use instrukt_core::state_db::rusqlite::{Transaction, params};

/// The message a stalled execution's session receives once.
pub const RECOVERY_MESSAGE: &str = "instrukt: the work this session was started for has no recorded completion. Finish it and record its evidence, or record why it cannot be completed.";

/// One dispatched execution the runner watches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Execution {
    pub project: ProjectSlug,
    pub todo: TodoSlug,
    pub role: RoleName,
    pub session: SessionRef,
    /// The workflow state at the last look.
    pub state: String,
    #[serde(default)]
    pub recovery_sent: bool,
    #[serde(default)]
    pub anomaly_raised: bool,
    /// How long the other computer it runs on has been away.
    #[serde(default)]
    pub absence: Absence,
}

/// What a tick does for an execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing now: the session works, waits in its thread, or cannot be
    /// observed (retried next tick).
    Wait,
    /// The session moved the work on; recovery starts afresh.
    Progressed,
    /// Send the one recovery message.
    Recover,
    /// Report the anomaly.
    RaiseAnomaly,
    /// Already reported; nothing more.
    Reported,
}

/// What a tick read about an execution whose session still holds its
/// todo's execution claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    /// The workflow state moved on since the last look.
    pub progressed: bool,
    /// The todo carries any dispatch hold, as workflow's assignment relays it.
    pub held: bool,
    /// The todo waits on a person, as workflow's assignment relays it.
    pub waits_on_person: bool,
    /// A role attempt of the todo is live, as workflow's assignment states.
    pub role_attempt_live: bool,
    /// The session's last run ended on a quota and its work is still to go
    /// on: as soon as the session has a choice left, or with the reset.
    pub waits_on_quota: bool,
    /// The recovery input sent for the current state ended without being
    /// confirmed.
    pub unconfirmed: bool,
    /// The session as the runtime reports it.
    pub observed: Observation,
}

/// The step for `execution` after the tick read `look`: progress first;
/// then a held todo, a todo waiting on a person, a todo with a live role
/// attempt, or a session waiting on a quota is left alone, whatever its thread shows or an earlier recovery
/// input became; then an unconfirmed recovery input is reported; then the
/// session's state decides.
pub fn step(execution: &Execution, look: &Look) -> Step {
    if look.progressed {
        return Step::Progressed;
    }
    if look.held || look.waits_on_person || look.role_attempt_live || look.waits_on_quota {
        return Step::Wait;
    }
    if look.unconfirmed && !execution.anomaly_raised {
        return Step::RaiseAnomaly;
    }
    match &look.observed {
        Observation::Unobservable(_)
        | Observation::State(
            SessionState::Running | SessionState::Waiting | SessionState::NeedsInput,
        ) => Step::Wait,
        Observation::State(
            SessionState::InputReady | SessionState::EndedFailed | SessionState::Gone,
        ) => match (execution.recovery_sent, execution.anomaly_raised) {
            (false, _) => Step::Recover,
            (true, false) => Step::RaiseAnomaly,
            (true, true) => Step::Reported,
        },
    }
}

/// Move observation to the confirmed successor in the replacement transaction.
pub fn replace_session(
    tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
    project: &instrukt_core::ids::ProjectSlug,
    todo_id: &str,
    role: &instrukt_core::ids::RoleName,
    stopped: &instrukt_core::ids::SessionRef,
    successor: &instrukt_core::ids::SessionRef,
) -> Result<(), StateError> {
    tx.execute(
        "UPDATE executions SET session=?5,recovery_sent=0,anomaly_raised=0,absence=NULL
         WHERE project=?1 AND todo_id=?2 AND role=?3 AND session=?4",
        instrukt_core::state_db::rusqlite::params![
            project.as_str(),
            todo_id,
            role.as_str(),
            stopped.to_string(),
            successor.to_string()
        ],
    )
    .map_err(crate::state::sql(&crate::state::db_path(tx)))?;
    Ok(())
}

/// A tick's observations could not be saved with their conditions.
#[derive(Debug, thiserror::Error)]
pub enum ObserveError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    EventLog(#[from] EventLogError),
    #[error(transparent)]
    Work(#[from] WorkInterfaceError),
}

/// What one tick's look changed about an execution, saved with it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Transition {
    /// The execution was reported as stopped in this tick.
    Stalled {
        execution: Execution,
        cause: StalledCause,
    },
    /// The claim-holding session began a wait for input (`true`) or was
    /// observed not waiting (`false`).
    Wait { execution: Execution, waiting: bool },
    /// The execution was dropped: its claim was released, transferred or
    /// finished.
    Released { execution: Execution },
}

/// What the tick's look says of the session's wait for input: begun,
/// ended, or not observed either way.
fn waiting(look: &Look) -> Option<bool> {
    if look.progressed || look.held || look.waits_on_person {
        return Some(false);
    }
    match &look.observed {
        Observation::State(SessionState::NeedsInput) => Some(true),
        Observation::State(
            SessionState::Running
            | SessionState::Waiting
            | SessionState::InputReady
            | SessionState::EndedFailed
            | SessionState::Gone,
        ) => Some(false),
        Observation::Unobservable(_) => None,
    }
}

/// Why an execution reported in this tick stalled: its recovery found the
/// session gone, or its observed ending.
fn stalled_cause(observed: &Observation, gone_on_send: bool) -> StalledCause {
    match observed {
        _ if gone_on_send => StalledCause::Gone,
        Observation::State(SessionState::EndedFailed) => StalledCause::Failed,
        Observation::State(SessionState::Gone) => StalledCause::Gone,
        _ => StalledCause::Stopped,
    }
}

/// Starts the orchestrator that goes on with `todo` on this computer, in
/// place of `stopped` on one that is away.
pub(crate) fn continue_todo_here(
    cx: &crate::dispatch::DispatchContext<'_>,
    config: &Configuration,
    work: &crate::interfaces::WorkPorts,
    project: &ProjectRef,
    todo: &TodoSlug,
    role: &RoleName,
    stopped: &SessionRef,
) -> Result<crate::keyed::Launch, SessionsError> {
    let refused = |error: &dyn std::fmt::Display| SessionsError::Refused(error.to_string());
    let sessions = Sessions::new(cx.home, config, cx.env, cx.runtimes);
    let adapter = sessions.adapter()?;
    // Without a runtime here nothing could take over.
    adapter.environment(cx.home)?;
    let continuation = work
        .placements
        .continue_here(project, todo, stopped)
        .map_err(|error| refused(&error))?;
    let mut request = crate::keyed::request(cx.home, adapter.as_ref(), &continuation.key)?;
    request.candidates = Some(config.agents()?.select(Some(role.as_str()), None)?);
    crate::keyed::continue_here(
        adapter.as_ref(),
        &crate::runtime::FollowupAssignment {
            bindings: Some(work.bindings.as_ref()),
            original_request: None,
            invocation: cx.invocation,
            request: &request,
            session: stopped,
            worktree_path: None,
            project: Some(project.slug.as_str()),
            now: cx.now,
        },
        &continuation.worktree,
    )
}

/// What one look at a project's executions goes by.
pub(crate) struct Round<'a> {
    pub(crate) config: &'a Configuration,
    pub(crate) workflow: &'a dyn WorkflowAssignments,
    pub(crate) work: &'a crate::interfaces::WorkPorts,
    pub(crate) project: &'a ProjectRef,
    pub(crate) offered: &'a [PickupCandidate],
    pub(crate) computers: &'a BuildComputers<'a>,
}

/// The runner's watched executions.
pub struct Executions<'a> {
    state: &'a RunnerState,
}

impl<'a> Executions<'a> {
    pub fn new(state: &'a RunnerState) -> Self {
        Self { state }
    }

    /// Every watched execution whose todo is still in the work record.
    fn load(&self) -> Result<Vec<Execution>, StateError> {
        let loaded = self.state.read(|conn, path| {
            let sql = state::sql(path);
            let mut statement = conn
                .prepare(
                    "SELECT e.project, t.slug, e.role, e.session, e.workflow_state,
                        e.recovery_sent, e.anomaly_raised, e.absence
                     FROM executions e JOIN todos t ON t.id = e.todo_id
                     ORDER BY e.rowid",
                )
                .map_err(&sql)?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, bool>(5)?,
                        row.get::<_, bool>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                })
                .map_err(&sql)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(&sql)?;
            rows.into_iter()
                .map(
                    |(
                        project,
                        todo,
                        role,
                        session,
                        workflow_state,
                        recovery_sent,
                        anomaly_raised,
                        absence,
                    )| {
                        Ok(Execution {
                            project: ProjectSlug::parse(&project)
                                .map_err(|e| state::invalid(path, e))?,
                            todo: TodoSlug::parse(&todo).map_err(|e| state::invalid(path, e))?,
                            role: RoleName::parse(&role).map_err(|e| state::invalid(path, e))?,
                            session: SessionRef::parse(&session)
                                .map_err(|e| state::invalid(path, e))?,
                            state: workflow_state,
                            recovery_sent,
                            anomaly_raised,
                            absence: absence
                                .map(|text| serde_json::from_str(&text))
                                .transpose()
                                .map_err(|e| state::invalid(path, e))?
                                .unwrap_or_default(),
                        })
                    },
                )
                .collect::<Result<Vec<_>, StateError>>()
        })?;
        Ok(loaded.unwrap_or_default())
    }

    pub(crate) fn stopped(&self) -> Result<Vec<Execution>, StateError> {
        Ok(self
            .load()?
            .into_iter()
            .filter(|execution| execution.anomaly_raised)
            .collect())
    }

    /// Replaces every watched execution with `executions` and applies the
    /// tick's `transitions`, appending their conditions, in one transaction.
    fn save(
        &self,
        executions: &[Execution],
        transitions: &[Transition],
        fleet: &dyn FleetRecord,
        now: jiff::Timestamp,
    ) -> Result<(), ObserveError> {
        self.state.write(|tx| {
            let path = state::db_path(tx);
            tx.execute("DELETE FROM executions", [])
                .map_err(state::sql(&path))?;
            for execution in executions {
                insert(tx, execution)?;
            }
            let mut context = None;
            for transition in transitions {
                self.apply(tx, &mut context, fleet, now, transition)?;
            }
            Ok(())
        })
    }

    /// Applies one transition inside `tx`; `context` is built on the first
    /// append.
    fn apply(
        &self,
        tx: &Transaction<'_>,
        context: &mut Option<EmissionContext>,
        fleet: &dyn FleetRecord,
        now: jiff::Timestamp,
        transition: &Transition,
    ) -> Result<(), ObserveError> {
        let path = state::db_path(tx);
        let (Transition::Stalled { execution, .. }
        | Transition::Wait { execution, .. }
        | Transition::Released { execution }) = transition;
        let Some(id) = state::todo_id(tx, execution.project.as_str(), execution.todo.as_str())?
        else {
            return Ok(());
        };
        let key = params![
            execution.project.as_str(),
            id,
            execution.session.to_string()
        ];
        let event = match transition {
            Transition::Stalled { execution, cause } => Event::AttentionExecutionStalled {
                project: execution.project.clone(),
                todo: execution.todo.clone(),
                session: Some(execution.session.clone()),
                workflow_state: execution.state.clone(),
                cause: *cause,
                model_order: Vec::new(),
            },
            Transition::Wait { waiting: false, .. } | Transition::Released { .. } => {
                tx.execute(
                    "UPDATE input_waits SET waiting = 0
                     WHERE project = ?1 AND todo_id = ?2 AND session = ?3",
                    key,
                )
                .map_err(state::sql(&path))?;
                return Ok(());
            }
            Transition::Wait {
                execution,
                waiting: true,
            } => {
                let begun = tx
                    .execute(
                        "INSERT INTO input_waits (project, todo_id, session, wait, waiting)
                         VALUES (?1, ?2, ?3, 1, 1)
                         ON CONFLICT (project, todo_id, session)
                         DO UPDATE SET wait = wait + 1, waiting = 1 WHERE waiting = 0",
                        key,
                    )
                    .map_err(state::sql(&path))?;
                if begun == 0 {
                    return Ok(());
                }
                let wait: u64 = tx
                    .query_row(
                        "SELECT wait FROM input_waits
                         WHERE project = ?1 AND todo_id = ?2 AND session = ?3",
                        key,
                        |row| row.get(0),
                    )
                    .map_err(state::sql(&path))?;
                Event::AttentionInputWaiting {
                    project: execution.project.clone(),
                    todo: execution.todo.clone(),
                    session: execution.session.clone(),
                    workflow_state: execution.state.clone(),
                    wait,
                }
            }
        };
        let context = match context {
            Some(context) => context,
            None => context.insert(fleet_attention::context(self.state.home(), now, None)?),
        };
        let runnable = fleet.runnable_remains(tx, &execution.project)?;
        fleet_attention::condition(tx, context, &event, runnable)?;
        Ok(())
    }

    /// Where `session` runs when that is another computer.
    fn elsewhere(&self, session: &SessionRef) -> Option<crate::runtime::SessionPlace> {
        use crate::runtime::SessionPlaces as _;
        crate::keyed::RecordedPlaces
            .place(self.state.home(), session)
            .inspect_err(|error| tracing::warn!(event = "session_place_unreadable", %error))
            .ok()
            .flatten()
    }

    /// Goes on with the todo of `execution` on this computer, whose session
    /// ran at `elsewhere`. First its commands and commits stop counting,
    /// then a new session takes over from the record and the last commits
    /// that arrived. Each step that is repeated finds what it did before.
    fn continue_here(
        &self,
        cx: &crate::dispatch::DispatchContext<'_>,
        config: &Configuration,
        work: &crate::interfaces::WorkPorts,
        project: &ProjectRef,
        execution: &mut Execution,
        elsewhere: &crate::runtime::SessionPlace,
    ) {
        match continue_todo_here(
            cx,
            config,
            work,
            project,
            &execution.todo,
            &execution.role,
            &execution.session,
        ) {
            Ok(launch) => {
                tracing::warn!(event = "todo_continued_here", project = %project.slug, todo = %execution.todo, away = %elsewhere.environment, session = %launch.thread.session);
                crate::interfaces::record_session_attribution(
                    cx.invocation.attribution(),
                    self.state.home(),
                    launch.thread.session.clone(),
                    execution.role.clone(),
                    launch.selection.as_ref(),
                    crate::interfaces::AttributionScope::Project(project.slug.clone()),
                    cx.now,
                );
                execution.session = launch.thread.session;
                execution.recovery_sent = false;
                execution.anomaly_raised = false;
                execution.absence = Absence::default();
            }
            Err(error) => {
                tracing::warn!(event = "todo_continuation_pending", project = %project.slug, todo = %execution.todo, %error);
            }
        }
    }

    /// Starts watching an execution, replacing any for the same todo.
    pub fn record(&self, execution: Execution) -> Result<(), StateError> {
        self.state.write(|tx| {
            let path = state::db_path(tx);
            let Some(id) = state::todo_id(tx, execution.project.as_str(), execution.todo.as_str())?
            else {
                return Err(state::invalid(
                    &path,
                    format!(
                        "no local todo `{}` to watch an execution of",
                        execution.todo
                    ),
                ));
            };
            tx.execute(
                "DELETE FROM executions WHERE project = ?1 AND todo_id = ?2",
                params![execution.project.as_str(), id],
            )
            .map_err(state::sql(&path))?;
            // A session taking the todo up again is not waiting yet; its
            // next wait continues its count.
            tx.execute(
                "UPDATE input_waits SET waiting = 0
                 WHERE project = ?1 AND todo_id = ?2 AND session = ?3",
                params![
                    execution.project.as_str(),
                    id,
                    execution.session.to_string()
                ],
            )
            .map_err(state::sql(&path))?;
            insert(tx, &execution)
        })
    }

    /// Observes `project`'s executions. `offered` are the todos work offers
    /// for pickup: an execution whose todo is among them was released.
    pub(crate) fn observe(
        &self,
        cx: &crate::dispatch::DispatchContext<'_>,
        round: &Round<'_>,
    ) -> Result<(), ObserveError> {
        let Round {
            config,
            workflow,
            work,
            project,
            offered,
            computers,
        } = *round;
        let bindings = work.bindings.as_ref();
        let mut executions = self.load()?;
        // Reconstruct any missing watch for an active task run whose binding and
        // claim are already held (e.g., crash between acceptance and execution write).
        let active_tasks = match bindings.active_task_bindings(project) {
            Ok(active) => active,
            Err(err) => {
                tracing::warn!(
                    event = "active_task_bindings_unreadable",
                    project = %project.slug,
                    error = %err
                );
                Vec::new()
            }
        };
        for active in active_tasks {
            if executions
                .iter()
                .any(|e| e.project == project.slug && e.todo == active.todo)
                || offered.iter().any(|c| c.todo == active.todo)
            {
                continue;
            }
            match workflow.assignment(project, &active.todo) {
                Ok(Some(assignment)) if assignment.holder.as_ref() == Some(&active.session) => {
                    executions.push(Execution {
                        project: project.slug.clone(),
                        todo: active.todo,
                        role: active.role,
                        session: active.session,
                        state: assignment.state,
                        recovery_sent: false,
                        anomaly_raised: false,
                        absence: Absence::default(),
                    });
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        event = "task_watch_unreconstructable",
                        project = %project.slug,
                        todo = %active.todo,
                        session = %active.session,
                        error = %err
                    );
                }
            }
        }
        let env = cx.env;
        let sessions = Sessions::new(self.state.home(), config, env, cx.runtimes);
        let mut kept = Vec::with_capacity(executions.len());
        let mut transitions = Vec::new();
        for mut execution in executions.drain(..) {
            if execution.project != project.slug {
                kept.push(execution);
                continue;
            }
            if offered.iter().any(|c| c.todo == execution.todo) {
                tracing::debug!(event = "execution_released", todo = %execution.todo, session = %execution.session);
                transitions.push(Transition::Released { execution });
                continue;
            }
            let assignment = match workflow.assignment(project, &execution.todo) {
                Ok(Some(assignment)) => assignment,
                Ok(None) => {
                    tracing::debug!(event = "execution_finished", todo = %execution.todo, session = %execution.session);
                    transitions.push(Transition::Released { execution });
                    continue;
                }
                Err(err) => {
                    tracing::warn!(event = "execution_unassessable", todo = %execution.todo, error = %err);
                    kept.push(execution);
                    continue;
                }
            };
            if assignment.holder.as_ref() != Some(&execution.session) {
                tracing::debug!(event = "execution_released", todo = %execution.todo, session = %execution.session);
                transitions.push(Transition::Released { execution });
                continue;
            }
            let current = assignment.state;
            let progressed = current != execution.state;
            let (observed, waits_on_quota) = if progressed {
                (Observation::Unobservable(String::new()), false)
            } else {
                sessions
                    .observe(&execution.session, cx.now)
                    .unwrap_or_else(|err| (Observation::Unobservable(err.to_string()), false))
            };
            if let Some(elsewhere) = self.elsewhere(&execution.session) {
                let due = !assignment.held && !assignment.waits_on_person;
                let seen = match &observed {
                    Observation::Unobservable(_) if progressed => Seen::Reachable,
                    Observation::State(_) => Seen::Reachable,
                    // Whoever reaches nobody learns nothing of the others.
                    Observation::Unobservable(_) if due && computers.connected() => Seen::Away,
                    Observation::Unobservable(_) => Seen::Uncounted,
                };
                execution.absence = execution.absence.after(seen, cx.now);
                let placed = work.placements.placement(project, &execution.todo)?;
                // Taken back already, but its session was not replaced yet.
                if placed.is_none() || execution.absence.is_over() {
                    self.continue_here(cx, config, work, project, &mut execution, &elsewhere);
                    kept.push(execution);
                    continue;
                }
            }
            let active_binding =
                match bindings.active_session_binding(project, &execution.todo, &execution.session)
                {
                    Ok(binding) => binding,
                    Err(err) => {
                        tracing::warn!(
                            event = "execution_binding_unreadable",
                            project = %execution.project,
                            todo = %execution.todo,
                            session = %execution.session,
                            error = %err
                        );
                        kept.push(execution);
                        continue;
                    }
                };
            let is_task_execution = active_binding
                .as_ref()
                .is_some_and(|b| b.assignment == crate::interfaces::AssignmentKind::Task);
            let key = active_binding.map(|b| b.semantic_key);
            if is_task_execution && observed == Observation::State(SessionState::Gone) {
                let reported = execution.anomaly_raised;
                execution.recovery_sent = true;
                execution.anomaly_raised = true;
                if !reported {
                    tracing::warn!(
                        event = "execution_incomplete",
                        todo = %execution.todo,
                        session = %execution.session,
                        "task preparing session is gone; stalling in place without replacement"
                    );
                    anomaly::notify(
                        self.state.home(),
                        config,
                        env,
                        cx.company,
                        &execution.session.to_string(),
                        None,
                        cx.now,
                    );
                    transitions.push(Transition::Stalled {
                        execution: execution.clone(),
                        cause: StalledCause::Gone,
                    });
                }
                transitions.push(Transition::Wait {
                    execution: execution.clone(),
                    waiting: false,
                });
                kept.push(execution);
                continue;
            }
            // Besides a confirmed gone thread, an idle one in another runtime
            // project than its checkout's own is succeeded (never for tasks).
            let succeed = !is_task_execution
                && (observed == Observation::State(SessionState::Gone)
                    || (matches!(
                        observed,
                        Observation::State(SessionState::InputReady | SessionState::EndedFailed)
                    ) && key.as_ref().is_some_and(|key| {
                        sessions.adapter().is_ok_and(|adapter| {
                            crate::keyed::request(self.state.home(), adapter.as_ref(), key)
                                .and_then(|request| {
                                    let thread = adapter.read_state(&execution.session)?;
                                    crate::keyed::idle_misplaced(
                                        adapter.as_ref(),
                                        &request.checkout,
                                        &thread,
                                        Some(key),
                                    )
                                })
                                .unwrap_or_else(|error| {
                                    tracing::warn!(event="execution_placement_unverified",%key,%error);
                                    false
                                })
                        })
                    })));
            if succeed && let Some(key) = key {
                match sessions.adapter().and_then(|adapter| {
                    let mut request =
                        crate::keyed::request(self.state.home(), adapter.as_ref(), &key)?;
                    request.candidates = Some(
                        config
                            .agents()?
                            .select(Some(execution.role.as_str()), None)?,
                    );
                    request.title = if key.starts_with("instrukt:task:") {
                        format!("task · {}", execution.todo)
                    } else {
                        format!("{} · {}", execution.role, execution.todo)
                    };
                    crate::keyed::succeed(
                        adapter.as_ref(),
                        &crate::runtime::FollowupAssignment {
                            bindings: Some(bindings),
                            original_request: None,
                            invocation: cx.invocation,
                            request: &request,
                            session: &execution.session,
                            worktree_path: None,
                            project: Some(project.slug.as_str()),
                            now: cx.now,
                        },
                    )
                }) {
                    Ok(launch) => {
                        crate::interfaces::record_session_attribution(
                            cx.invocation.attribution(),
                            self.state.home(),
                            launch.thread.session.clone(),
                            execution.role.clone(),
                            launch.selection.as_ref(),
                            crate::interfaces::AttributionScope::Project(project.slug.clone()),
                            cx.now,
                        );
                        execution.session = launch.thread.session;
                        execution.recovery_sent = false;
                        execution.anomaly_raised = false;
                    }
                    Err(error) => {
                        tracing::warn!(event="execution_successor_pending",%key,%error);
                    }
                }
                kept.push(execution);
                continue;
            }
            let recovery_id = format!("recovery:{}:{}", execution.session, execution.state);
            // The recovery input's outcome is read only where it can decide
            // the step: progress, a dispatch hold, a person wait and a live
            // role attempt come first, and an execution already reported is
            // not reported again.
            let unconfirmed = !progressed
                && !assignment.held
                && !assignment.waits_on_person
                && !assignment.role_attempt_live
                && !execution.anomaly_raised
                && matches!(
                    crate::inputs::outcome(self.state, &execution.session, &recovery_id)?,
                    crate::inputs::InputOutcome::Unconfirmed
                        | crate::inputs::InputOutcome::SetAside
                        | crate::inputs::InputOutcome::Failed
                );
            let look = Look {
                progressed,
                held: assignment.held,
                waits_on_person: assignment.waits_on_person,
                role_attempt_live: assignment.role_attempt_live,
                waits_on_quota,
                unconfirmed,
                observed,
            };
            let task_wake_pending = is_task_execution
                && self
                    .state
                    .read(|conn, path| {
                        conn.query_row(
                            "SELECT EXISTS(SELECT 1 FROM runtime_inputs WHERE runtime=?1 AND session=?2 AND kind='task' AND state IN ('pending','selected','accepted'))",
                            params![
                                execution.session.runtime.as_str(),
                                execution.session.id.as_str(),
                            ],
                            |r| r.get::<_, bool>(0),
                        )
                        .map_err(state::sql(path))
                    })?
                    .unwrap_or(false);
            let reported = execution.anomaly_raised;
            let mut gone_on_send = false;
            let next = match step(&execution, &look) {
                Step::Recover if task_wake_pending => Step::Wait,
                other => other,
            };
            match next {
                Step::Wait | Step::Reported => {}
                Step::Progressed => {
                    execution.state = current;
                    execution.recovery_sent = false;
                    execution.anomaly_raised = false;
                }
                Step::Recover => match sessions.send(
                    cx.invocation,
                    Some(bindings),
                    &execution.session,
                    &crate::inputs::Entry {
                        id: &recovery_id,
                        kind: crate::inputs::InputKind::Recovery,
                        assignment: None,
                        source_at: Some(&cx.now.to_string()),
                        arrived_at: cx.now,
                        intent: crate::inputs::Intent::Asap,
                        content: RECOVERY_MESSAGE,
                    },
                ) {
                    Ok(crate::inputs::InputOutcome::Pending) => {
                        tracing::debug!(event="execution_recovery_pending",session=%execution.session);
                    }
                    Ok(
                        crate::inputs::InputOutcome::Accepted
                        | crate::inputs::InputOutcome::Entered,
                    ) => {
                        execution.recovery_sent = true;
                        tracing::info!(event = "execution_recovery_sent", todo = %execution.todo, session = %execution.session);
                    }
                    Ok(
                        crate::inputs::InputOutcome::Unconfirmed
                        | crate::inputs::InputOutcome::SetAside
                        | crate::inputs::InputOutcome::Failed,
                    ) => {
                        execution.recovery_sent = true;
                        execution.anomaly_raised = true;
                        tracing::warn!(event="execution_incomplete", todo=%execution.todo, session=%execution.session);
                        let deep_link = sessions.adapter().ok().and_then(|adapter| {
                            anomaly::best_effort_thread_link(adapter.as_ref(), &execution.session)
                        });
                        anomaly::notify(
                            self.state.home(),
                            config,
                            env,
                            cx.company,
                            &execution.session.to_string(),
                            deep_link.as_deref(),
                            cx.now,
                        );
                    }
                    Err(err @ SessionsError::Gone(_)) => {
                        tracing::warn!(event = "execution_recovery_undeliverable", todo = %execution.todo, session = %execution.session, error = %err);
                        gone_on_send = true;
                        execution.recovery_sent = true;
                        execution.anomaly_raised = true;
                        anomaly::notify(
                            self.state.home(),
                            config,
                            env,
                            cx.company,
                            &execution.session.to_string(),
                            None,
                            cx.now,
                        );
                    }
                    Err(err) => {
                        if look.observed == Observation::State(SessionState::Gone) {
                            execution.recovery_sent = true;
                            execution.anomaly_raised = true;
                            tracing::warn!(event = "execution_recovery_undeliverable", todo = %execution.todo, session = %execution.session, error = %err);
                            anomaly::notify(
                                self.state.home(),
                                config,
                                env,
                                cx.company,
                                &execution.session.to_string(),
                                None,
                                cx.now,
                            );
                        } else {
                            tracing::warn!(event = "execution_recovery_pending", todo = %execution.todo, session = %execution.session, error = %err);
                        }
                    }
                },
                Step::RaiseAnomaly => {
                    execution.recovery_sent = true;
                    execution.anomaly_raised = true;
                    tracing::warn!(event = "execution_incomplete", todo = %execution.todo, session = %execution.session);
                    let deep_link = (look.observed != Observation::State(SessionState::Gone))
                        .then(|| {
                            sessions.adapter().ok().and_then(|adapter| {
                                anomaly::best_effort_thread_link(
                                    adapter.as_ref(),
                                    &execution.session,
                                )
                            })
                        })
                        .flatten();
                    anomaly::notify(
                        self.state.home(),
                        config,
                        env,
                        cx.company,
                        &execution.session.to_string(),
                        deep_link.as_deref(),
                        cx.now,
                    );
                }
            }
            if execution.anomaly_raised && !reported {
                transitions.push(Transition::Stalled {
                    execution: execution.clone(),
                    cause: stalled_cause(&look.observed, gone_on_send),
                });
            }
            if let Some(waiting) = waiting(&look) {
                transitions.push(Transition::Wait {
                    execution: execution.clone(),
                    waiting,
                });
            }
            kept.push(execution);
        }
        self.save(&kept, &transitions, work.fleet.as_ref(), cx.now)
    }
}

/// Writes `execution`'s row; one whose todo left the work record is
/// released and not kept.
fn insert(
    tx: &instrukt_core::state_db::rusqlite::Connection,
    execution: &Execution,
) -> Result<(), StateError> {
    let path = state::db_path(tx);
    let Some(id) = state::todo_id(tx, execution.project.as_str(), execution.todo.as_str())? else {
        return Ok(());
    };
    let absence = (execution.absence != Absence::default())
        .then(|| serde_json::to_string(&execution.absence))
        .transpose()
        .map_err(|e| state::invalid(&path, e))?;
    tx.execute(
        "INSERT OR REPLACE INTO executions (project, todo_id, role, session, workflow_state,
            recovery_sent, anomaly_raised, absence)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            execution.project.as_str(),
            id,
            execution.role.as_str(),
            execution.session.to_string(),
            execution.state,
            execution.recovery_sent,
            execution.anomaly_raised,
            absence,
        ],
    )
    .map_err(state::sql(&path))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::home::Home;
    use instrukt_core::state_db::{StateDb, Store, StoreDb, rusqlite};

    fn execution(recovery_sent: bool, anomaly_raised: bool) -> Execution {
        Execution {
            project: ProjectSlug::parse("demo").unwrap(),
            todo: TodoSlug::parse("weekly").unwrap(),
            role: RoleName::parse("task-runner").unwrap(),
            session: SessionRef::parse("rt:s1").unwrap(),
            state: "running".into(),
            recovery_sent,
            anomaly_raised,
            absence: Absence::default(),
        }
    }

    /// A look with no progress, no person wait, no live role attempt and no
    /// unconfirmed input.
    fn seen(observed: Observation) -> Look {
        Look {
            progressed: false,
            held: false,
            waits_on_person: false,
            role_attempt_live: false,
            waits_on_quota: false,
            unconfirmed: false,
            observed,
        }
    }

    /// The home's database as version 75 left it, with one watched execution.
    fn version_75(home: &Home) {
        drop(StateDb::open(home).unwrap());
        let db = rusqlite::Connection::open(home.state_db_file()).unwrap();
        db.execute_batch(
            "DROP TABLE webhook_refusals;
             ALTER TABLE wakeups DROP COLUMN adhoc_turns_at;
             DROP TABLE customer_channels;
             DROP TABLE channel_agents;
             DROP TABLE channel_thread_notes;
             ALTER TABLE conversation_turns DROP COLUMN channel;
             DROP TABLE todo_list_keepers;
             DROP INDEX todo_remote_commands_name;
             DROP TABLE hosted_todos;
             ALTER TABLE executions DROP COLUMN absence;
             INSERT INTO todos(id,project,slug,kind,status,created_at,created_by,revision,catch_up,sequence)
             VALUES ('t1','demo','weekly','change','active','2030-01-01T10:00:00Z','{}',1,'skip',1);
             INSERT INTO executions(project,todo_id,role,session,workflow_state,recovery_sent,anomaly_raised)
             VALUES ('demo','t1','todo-owner','rt:s1','running',1,0);
             PRAGMA user_version = 75;",
        )
        .unwrap();
    }

    #[test]
    fn an_execution_watched_before_todos_ran_elsewhere_is_kept_and_was_never_away() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        version_75(&home);

        drop(StoreDb::open_migrating(&Store::state(&home)).unwrap());

        let kept = Executions::new(&RunnerState::new(&home)).load().unwrap();
        let [kept] = kept.as_slice() else {
            panic!("{kept:?}");
        };
        assert_eq!(kept.todo.as_str(), "weekly");
        assert_eq!(kept.role.as_str(), "todo-owner");
        assert_eq!(kept.session.to_string(), "rt:s1");
        assert_eq!(kept.state, "running");
        assert_eq!((kept.recovery_sent, kept.anomaly_raised), (true, false));
        assert_eq!(kept.absence, Absence::default());
    }

    #[test]
    fn an_ended_session_without_progress_is_sent_once_then_reported_once() {
        let ended = seen(Observation::State(SessionState::InputReady));
        assert_eq!(step(&execution(false, false), &ended), Step::Recover);
        assert_eq!(step(&execution(true, false), &ended), Step::RaiseAnomaly);
        assert_eq!(step(&execution(true, true), &ended), Step::Reported);
        let gone = seen(Observation::State(SessionState::Gone));
        assert_eq!(step(&execution(false, false), &gone), Step::Recover);
    }

    #[test]
    fn working_waiting_unobservable_or_progressing_sessions_are_left_alone() {
        for observed in [
            Observation::State(SessionState::Running),
            Observation::State(SessionState::Waiting),
            Observation::State(SessionState::NeedsInput),
            Observation::Unobservable("timed out".into()),
        ] {
            assert_eq!(step(&execution(true, false), &seen(observed)), Step::Wait);
        }
        assert_eq!(
            waiting(&seen(Observation::State(SessionState::Waiting))),
            Some(false)
        );
        let progressed = Look {
            progressed: true,
            ..seen(Observation::State(SessionState::EndedFailed))
        };
        assert_eq!(step(&execution(true, true), &progressed), Step::Progressed);
    }

    #[test]
    fn an_ended_session_whose_todo_waits_on_a_person_is_left_alone() {
        let waiting = Look {
            waits_on_person: true,
            ..seen(Observation::State(SessionState::InputReady))
        };
        assert_eq!(step(&execution(false, false), &waiting), Step::Wait);
        assert_eq!(step(&execution(true, false), &waiting), Step::Wait);
    }

    #[test]
    fn an_ended_session_whose_role_attempt_is_live_is_left_alone() {
        let helped = Look {
            role_attempt_live: true,
            waits_on_quota: false,
            ..seen(Observation::State(SessionState::InputReady))
        };
        assert_eq!(step(&execution(false, false), &helped), Step::Wait);
        assert_eq!(step(&execution(true, false), &helped), Step::Wait);
    }

    #[test]
    fn an_unconfirmed_recovery_input_is_reported_only_outside_a_person_wait() {
        let unconfirmed = Look {
            unconfirmed: true,
            ..seen(Observation::State(SessionState::Running))
        };
        assert_eq!(
            step(&execution(true, false), &unconfirmed),
            Step::RaiseAnomaly
        );
        let waiting = Look {
            waits_on_person: true,
            ..unconfirmed
        };
        assert_eq!(step(&execution(true, false), &waiting), Step::Wait);
    }

    /// Work's answer for these tests: runnable work always remains.
    struct Runnable;

    impl FleetRecord for Runnable {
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
            _: &ProjectSlug,
            _: &TodoSlug,
        ) -> Result<bool, WorkInterfaceError> {
            Ok(true)
        }

        fn has_manual_hold(
            &self,
            _: &Transaction<'_>,
            _: &ProjectSlug,
        ) -> Result<bool, WorkInterfaceError> {
            Ok(false)
        }
    }

    /// A home whose state database holds `demo`'s todo `weekly`.
    fn home() -> (tempfile::TempDir, instrukt_core::home::Home) {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = instrukt_core::home::Home::at_user_home(dir.path().to_path_buf());
        RunnerState::new(&home)
            .write(|tx| {
                tx.execute(
                    "INSERT INTO todos(id,project,slug,kind,status,created_at,created_by,revision,catch_up,sequence)
                     VALUES('weekly-id','demo','weekly','task','active','2026-11-03T10:00:00Z','{}',1,'once',1)",
                    [],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                Ok::<_, StateError>(())
            })
            .unwrap();
        (dir, home)
    }

    /// Saves one tick that observed `look` for the watched execution.
    fn tick(home: &instrukt_core::home::Home, look: &Look) {
        let watched = execution(false, false);
        let transitions: Vec<Transition> = waiting(look)
            .map(|waiting| Transition::Wait {
                execution: watched.clone(),
                waiting,
            })
            .into_iter()
            .collect();
        save(home, &transitions);
    }

    fn save(home: &instrukt_core::home::Home, transitions: &[Transition]) {
        let state = RunnerState::new(home);
        Executions::new(&state)
            .save(
                &[execution(false, false)],
                transitions,
                &Runnable,
                "2026-11-25T12:00:00Z".parse().unwrap(),
            )
            .unwrap();
    }

    /// The `data` of each logged event, oldest first.
    fn logged(home: &instrukt_core::home::Home) -> Vec<serde_json::Value> {
        RunnerState::new(home)
            .read(|conn, path| {
                let mut statement = conn
                    .prepare("SELECT payload FROM events ORDER BY seq")
                    .map_err(state::sql(path))?;
                statement
                    .query_map([], |row| row.get::<_, String>(0))
                    .map_err(state::sql(path))?
                    .map(|row| Ok(serde_json::from_str(&row.map_err(state::sql(path))?).unwrap()))
                    .collect::<Result<Vec<_>, StateError>>()
            })
            .unwrap()
            .unwrap_or_default()
    }

    fn waits(home: &instrukt_core::home::Home) -> Vec<u64> {
        logged(home)
            .iter()
            .filter_map(|data| data.get("wait").and_then(serde_json::Value::as_u64))
            .collect()
    }

    #[test]
    fn a_wait_after_the_session_worked_again_is_numbered_next() {
        let (_dir, home) = home();
        tick(&home, &seen(Observation::State(SessionState::NeedsInput)));
        tick(&home, &seen(Observation::State(SessionState::Running)));
        tick(&home, &seen(Observation::State(SessionState::NeedsInput)));
        assert_eq!(waits(&home), [1, 2]);
    }

    #[test]
    fn one_wait_observed_across_ticks_and_transient_looks_is_appended_once() {
        let (_dir, home) = home();
        tick(&home, &seen(Observation::State(SessionState::NeedsInput)));
        tick(&home, &seen(Observation::Unobservable("timed out".into())));
        tick(&home, &seen(Observation::State(SessionState::NeedsInput)));
        assert_eq!(waits(&home), [1]);
    }

    #[test]
    fn a_retained_session_taking_the_todo_up_again_continues_its_count() {
        let (_dir, home) = home();
        tick(&home, &seen(Observation::State(SessionState::NeedsInput)));
        save(
            &home,
            &[Transition::Released {
                execution: execution(false, false),
            }],
        );
        Executions::new(&RunnerState::new(&home))
            .record(execution(false, false))
            .unwrap();
        tick(&home, &seen(Observation::State(SessionState::NeedsInput)));
        assert_eq!(waits(&home), [1, 2]);
    }

    #[test]
    fn a_session_waiting_while_its_todo_waits_on_a_person_appends_nothing() {
        let (_dir, home) = home();
        tick(
            &home,
            &Look {
                waits_on_person: true,
                ..seen(Observation::State(SessionState::NeedsInput))
            },
        );
        assert!(logged(&home).is_empty());
    }

    #[test]
    fn an_ended_session_whose_todo_is_condition_held_is_left_alone() {
        let look = Look {
            held: true,
            waits_on_person: false,
            ..seen(Observation::State(SessionState::InputReady))
        };
        assert_eq!(step(&execution(false, false), &look), Step::Wait);
    }

    #[test]
    fn an_unconfirmed_recovery_input_on_a_condition_held_todo_is_left_alone() {
        let look = Look {
            held: true,
            waits_on_person: false,
            unconfirmed: true,
            ..seen(Observation::State(SessionState::Running))
        };
        assert_eq!(step(&execution(true, false), &look), Step::Wait);
    }

    #[test]
    fn a_session_waiting_while_its_todo_is_condition_held_appends_nothing() {
        let (_dir, home) = home();
        tick(
            &home,
            &Look {
                held: true,
                waits_on_person: false,
                ..seen(Observation::State(SessionState::NeedsInput))
            },
        );
        assert!(logged(&home).is_empty());
    }

    #[test]
    fn a_stalled_execution_carries_why_it_stalled() {
        let running = Observation::State(SessionState::Running);
        assert_eq!(stalled_cause(&running, false), StalledCause::Stopped);
        assert_eq!(
            stalled_cause(&Observation::State(SessionState::InputReady), false),
            StalledCause::Stopped
        );
        assert_eq!(
            stalled_cause(&Observation::State(SessionState::EndedFailed), false),
            StalledCause::Failed
        );
        assert_eq!(
            stalled_cause(&Observation::State(SessionState::Gone), false),
            StalledCause::Gone
        );
        assert_eq!(stalled_cause(&running, true), StalledCause::Gone);
    }

    #[test]
    fn a_stalled_execution_reported_again_appends_once() {
        let (_dir, home) = home();
        let stalled = Transition::Stalled {
            execution: execution(true, true),
            cause: StalledCause::Failed,
        };
        save(&home, std::slice::from_ref(&stalled));
        save(&home, &[stalled]);
        let logged = logged(&home);
        assert_eq!(logged.len(), 1);
        assert_eq!(logged[0].get("cause"), Some(&serde_json::json!("failed")));
    }
}
