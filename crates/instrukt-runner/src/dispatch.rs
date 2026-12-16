//! Todo dispatch (`work-dispatch`, "Execution contract", "Todo pickup" and
//! "Agent selection and intent checks"; `task-timing`, "Task and
//! schedule"), against the interfaces work and workflow implement.
//!
//! Per project with `todos` on, each tick: purge expired retained records,
//! start a reflection pass, read noticed or swept inbound GitHub controls
//! before pickup,
//! then — for the kinds `runner.autostart` enables — take work's pickup
//! candidates in order and ask workflow for each one's assignment, and
//! finish the reflection pass after pickup. A lane is dispatched into the
//! procedure declaring the lane flow's orchestrator role; a due task into
//! the procedure declaring `task-runner`. Before a session starts the
//! runner records its claim locally (reflected after pickup). An exhausted
//! agent order releases the runner's claim through work's command contract
//! and is an anomaly.

use instrukt_core::config::{AutostartConfig, AutostartPhase, Configuration, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::index::{GlobalIndex, IndexEntry, RoleProcedure};
use instrukt_core::state_db::StateDbError;
use instrukt_core::state_db::rusqlite::{Transaction, params};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::anomaly;
use crate::events::{Event, StalledCause};
use crate::executions::{Execution, Executions};
use crate::fleet_attention;
use crate::interfaces::{
    ClaimOutcome, Claimant, FleetRecord, HoldCause, Lane, PickupCandidate, ProjectRef,
    RunnerWiring, SessionBinding, TaskOutcome, TodoKind, WorkPorts, WorkflowAssignments,
};
use crate::launch;
use crate::sessions::{Observation, SessionState, Sessions, SessionsError, StartRequest};
use crate::state::{self, RunnerState, StateError};
use crate::timing::{self, Decision};

/// The role of the procedure that runs a due task.
pub const TASK_RUNNER_ROLE: &str = "task-runner";

/// What dispatch needs from the invocation.
pub struct DispatchContext<'a> {
    pub home: &'a Home,
    pub env: &'a Env,
    pub runtimes: &'a crate::runtime::RuntimeRegistry,
    pub company: Option<&'a dyn crate::interfaces::CompanyPorts>,
    pub now: Timestamp,
    pub tz: &'a TimeZone,
    pub previous_wake: Option<Timestamp>,
    pub state: &'a RunnerState,
    pub invocation: &'a crate::keyed::RuntimeInvocation,
}

/// What dispatch did with one todo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatched {
    Started {
        todo: TodoSlug,
    },
    ClaimedElsewhere {
        todo: TodoSlug,
    },
    Exhausted {
        todo: TodoSlug,
    },
    /// The start's result is unknown; the todo is held.
    StartUncertain {
        todo: TodoSlug,
    },
}

/// Whether `runner.autostart` admits automatic pickup for a candidate in
/// `phase` of `kind`. Master `enabled: false` halts all automatic pickup (even
/// when `work_gate_released` is true); otherwise either the phase/kind switch
/// permits pickup or an explicit build-entry hold release admits `Work`.
pub(crate) fn autostart_admits(
    autostart: &AutostartConfig,
    phase: AutostartPhase,
    kind: TodoKind,
    work_gate_released: bool,
) -> bool {
    autostart.enabled
        && (autostart.allows(phase, kind.as_str())
            || (phase == AutostartPhase::Work && work_gate_released))
}

/// Result of one project's todo dispatch pass.
pub struct DispatchOutcome {
    pub dispatched: Vec<Dispatched>,
    /// Number of newly appended co-review events that must be published to NATS
    /// before delivery runs on this tick.
    pub events_appended: usize,
    /// True when inbound reflection could not complete (lock busy, error, or
    /// GitHub unavailable) so noticed issue/PR numbers stay owed in memory.
    pub reflection_incomplete: bool,
}

/// Dispatches `project`'s eligible todos.
pub fn dispatch_project(
    cx: &DispatchContext<'_>,
    config: &Configuration,
    wiring: &RunnerWiring,
    project: &ProjectRef,
    reflection_scope: &crate::interfaces::ReflectionScope,
) -> DispatchOutcome {
    let (Some(work), Some(workflow)) = (&wiring.work, &wiring.workflow) else {
        tracing::debug!(event = "dispatch_unavailable", project = %project.slug);
        return DispatchOutcome {
            dispatched: Vec::new(),
            events_appended: 0,
            reflection_incomplete: false,
        };
    };
    match work.retention.purge_expired(project) {
        Ok(purged) if !purged.is_empty() => {
            tracing::info!(event = "retained_records_purged", project = %project.slug, count = purged.len())
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(event = "retention_purge_failed", project = %project.slug, error = %err)
        }
    }
    let standing =
        crate::_mention_dispatch::build_mention_standing(config, work, workflow.as_ref(), project);
    let mut reflection_incomplete = false;
    let mut pass = match work.reflection.begin_pass(project) {
        Ok(pass) => Some(pass),
        Err(err) => {
            tracing::warn!(event = "reflection_failed", project = %project.slug, error = %err);
            reflection_incomplete = true;
            None
        }
    };
    let inbound = if let Some(pass) = pass.as_mut() {
        match pass.pull_inbound(&standing, reflection_scope) {
            Ok(inbound) => {
                reflection_incomplete |= inbound.incomplete;
                inbound
            }
            Err(err) => {
                tracing::warn!(event = "reflection_failed", project = %project.slug, error = %err);
                reflection_incomplete = true;
                crate::interfaces::InboundPull::default()
            }
        }
    } else {
        crate::interfaces::InboundPull::default()
    };
    let pending_mentions = inbound.mentions;
    let pending_coreview = inbound.coreview;
    let mut events_appended = 0usize;
    if !pending_coreview.is_empty() {
        let log = crate::event_log::DbEventLog::new(cx.state.clone(), cx.now);
        let presence = crate::review::RuntimePresence::new(
            cx.home,
            cx.env,
            cx.runtimes,
            cx.state,
            Some(work.bindings.as_ref()),
            &project.slug,
            cx.now,
        );
        let (confirmed, appended) =
            crate::review::route_coreview_wakes(&project.slug, &log, &presence, pending_coreview);
        events_appended += appended;
        if let Some(pass) = pass.as_mut()
            && let Err(err) = pass.confirm_coreview_handovers(&confirmed)
        {
            tracing::warn!(
                event = "coreview_handover_confirm_failed",
                project = %project.slug,
                error = %err
            );
        }
    }
    // Pickup runs after inbound control reads and before outbound reflection:
    // freshly pulled holds and approvals take effect on this tick, and a claim
    // or hold pickup commits reflects on the same tick.
    let dispatched = pickup(cx, config, work, workflow.as_ref(), project);
    if !pending_mentions.is_empty() {
        let confirmed = crate::_mention_dispatch::hand_over_mentions(
            cx,
            config,
            work,
            workflow.as_ref(),
            project,
            pending_mentions,
        );
        if let Some(pass) = pass.as_mut()
            && let Err(err) = pass.confirm_mention_handovers(&confirmed)
        {
            tracing::warn!(
                event = "mention_handover_confirm_failed",
                project = %project.slug,
                error = %err
            );
        }
    }
    if let Some(pass) = pass {
        match pass.sync_reflection() {
            Ok(report) => {
                tracing::debug!(event = "reflection_synced", project = %project.slug, pending = report.pending.len())
            }
            Err(err) => {
                tracing::warn!(event = "reflection_failed", project = %project.slug, error = %err)
            }
        }
    }
    DispatchOutcome {
        dispatched,
        events_appended,
        reflection_incomplete,
    }
}

fn pickup(
    cx: &DispatchContext<'_>,
    config: &Configuration,
    work: &WorkPorts,
    workflow: &dyn WorkflowAssignments,
    project: &ProjectRef,
) -> Vec<Dispatched> {
    let offered = match work.pickup.pickup_candidates(project, &TodoKind::ALL) {
        Ok(candidates) => candidates,
        Err(err) => {
            tracing::warn!(event = "pickup_unreadable", project = %project.slug, error = %err);
            return Vec::new();
        }
    };
    if let Err(err) =
        Executions::new(cx.state).observe(cx, config, workflow, work, project, &offered)
    {
        tracing::warn!(event = "executions_unobservable", project = %project.slug, error = %err);
    }
    for candidate in &offered {
        hold_failed_firing(cx, work, project, candidate);
    }
    notify_task_failures(cx, config, project);
    let autostart = match config.runner_autostart() {
        Ok(autostart) => autostart,
        Err(err) => {
            tracing::warn!(event = "autostart_unreadable", error = %err);
            return Vec::new();
        }
    };
    if !autostart.enabled {
        return Vec::new();
    }
    let index = match GlobalIndex::load_readable(cx.home) {
        Ok(index) => index.unwrap_or_default(),
        Err(err) => {
            tracing::warn!(event = "index_unreadable", error = %err);
            return Vec::new();
        }
    };
    let env = PickupEnv {
        config,
        autostart: &autostart,
        work,
        workflow,
        index: &index,
        project,
    };
    offered
        .iter()
        .filter_map(|candidate| dispatch_one(cx, &env, candidate))
        .collect()
}

struct PickupEnv<'a> {
    config: &'a Configuration,
    autostart: &'a AutostartConfig,
    work: &'a WorkPorts,
    workflow: &'a dyn WorkflowAssignments,
    index: &'a GlobalIndex,
    project: &'a ProjectRef,
}

fn dispatch_one(
    cx: &DispatchContext<'_>,
    env: &PickupEnv<'_>,
    candidate: &PickupCandidate,
) -> Option<Dispatched> {
    let PickupEnv {
        config,
        autostart,
        work,
        workflow,
        index,
        project,
    } = *env;
    let todo = &candidate.todo;
    let assignment = match workflow.assignment(project, todo) {
        Ok(Some(assignment)) => assignment,
        Ok(None) => return None,
        Err(err) => {
            tracing::warn!(event = "assignment_unreadable", project = %project.slug, todo = %todo, error = %err);
            return None;
        }
    };
    if !autostart_admits(
        autostart,
        assignment.autostart_phase,
        candidate.kind,
        assignment.work_gate_released,
    ) {
        tracing::debug!(
            event = "todo_autostart_gated",
            project = %project.slug,
            todo = %todo,
            phase = assignment.autostart_phase.as_str(),
            kind = candidate.kind.as_str(),
        );
        return None;
    }
    let (role, occurrence) = match assignment.lane {
        Lane::TaskRun => {
            let occurrence = match select_task_occurrence(cx, project, candidate) {
                Ok(Some(occurrence)) => occurrence,
                Ok(None) => return None,
                Err(error) => {
                    tracing::warn!(event = "task_start_unreadable", error = %error);
                    return None;
                }
            };
            (RoleName::parse(TASK_RUNNER_ROLE).ok()?, Some(occurrence))
        }
        Lane::Prepare | Lane::Work => (assignment.orchestrator?, None),
    };
    let Some(procedure) = procedure_for_role(index, config, &role) else {
        tracing::warn!(event = "no_procedure_for_role", project = %project.slug, todo = %todo, role = %role, "no procedure of the selected flavor's domain declares this role");
        return None;
    };
    match work.claims.record_claim(project, todo, &Claimant::Runner) {
        Ok(ClaimOutcome::Claimed | ClaimOutcome::AlreadyHeld) => {}
        Ok(ClaimOutcome::ClaimedElsewhere) => {
            tracing::info!(event = "todo_claimed_elsewhere", project = %project.slug, todo = %todo);
            return Some(Dispatched::ClaimedElsewhere { todo: todo.clone() });
        }
        Err(err) => {
            tracing::warn!(event = "todo_claim_failed", project = %project.slug, todo = %todo, error = %err);
            return None;
        }
    }
    // A task's session learns which scheduled occurrence it executes, so
    // its start and outcome stamps can carry that occurrence.
    let brief = occurrence.map(|occurrence| format!("occurrence: {occurrence}"));
    let prepared = match launch::prepare(cx.home, procedure, Some(todo.as_str()), brief.as_deref())
    {
        Ok(prepared) => prepared,
        Err(err) => {
            tracing::warn!(event = "launch_refused", project = %project.slug, todo = %todo, error = %err);
            return None;
        }
    };
    let sessions = Sessions::new(cx.home, config, cx.env, cx.runtimes);
    let runtime = match sessions.runner_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::warn!(event="runtime_not_chosen",error=%error);
            return None;
        }
    };
    let bind_role = prepared.role.clone().unwrap_or(role);
    let reservation = match work.bindings.reserve_dispatch(
        project,
        todo,
        &bind_role,
        occurrence,
        &assignment.lane,
    ) {
        Ok(reservation) => reservation,
        Err(error) => {
            tracing::warn!(event="dispatch_reservation_pending",todo=%todo,error=%error);
            return Some(Dispatched::StartUncertain { todo: todo.clone() });
        }
    };
    let (dispatch_key, existing, placement) = match reservation {
        crate::interfaces::DispatchReservation::Existing(binding) => {
            (binding.key.clone(), Some(binding), None)
        }
        crate::interfaces::DispatchReservation::Start { key, worktree } => (key, None, worktree),
    };
    let label = if occurrence.is_some() {
        format!("task · {todo}")
    } else {
        format!("{bind_role} · {todo}")
    };
    let request = StartRequest {
        label: &label,
        now: cx.now,
        invocation: cx.invocation,
        message: &prepared.message,
        worktree: placement.as_ref().map(|p| p.branch.as_str()),
        cwd: Some(&project.root),
        key: Some(&dispatch_key),
        base: placement.as_ref().map(|p| p.base.as_str()),
        from: placement.as_ref().map(|p| p.from.as_str()),
    };
    let started = match existing {
        Some(binding) => sessions.followup(
            bind_role.as_str(),
            work.bindings.as_ref(),
            &binding.session,
            binding.worktree.as_deref(),
            binding.title.as_deref(),
            &request,
        ),
        None => sessions.start(bind_role.as_str(), work.bindings.as_ref(), &request),
    };
    let started = match started {
        Ok(started) => started,
        Err(SessionsError::OrderExhausted { tried }) => {
            if let Err(error) = work
                .bindings
                .release_unstarted(project, todo, &dispatch_key)
            {
                tracing::warn!(event="unstarted_reservation_retained",todo=%todo,error=%error);
                return Some(Dispatched::StartUncertain { todo: todo.clone() });
            }
            tracing::warn!(event = "dispatch_order_exhausted", project = %project.slug, todo = %todo, tried = ?tried);
            match work.claims.release_claim(project, todo, &Claimant::Runner) {
                Ok(()) => {
                    tracing::info!(event = "runner_claim_released", project = %project.slug, todo = %todo);
                }
                Err(err) => {
                    tracing::warn!(event = "runner_claim_release_failed", project = %project.slug, todo = %todo, error = %err);
                }
            }
            anomaly::notify(
                cx.home,
                config,
                cx.env,
                cx.company,
                &format!("{}/{todo}", project.slug),
                None,
                cx.now,
            );
            let stalled = Event::AttentionExecutionStalled {
                project: project.slug.clone(),
                todo: todo.clone(),
                session: None,
                workflow_state: assignment.state.clone(),
                cause: StalledCause::NeverStarted,
                model_order: tried,
            };
            if let Err(err) = exhausted(cx, work.fleet.as_ref(), &stalled) {
                tracing::warn!(event = "attention_unrecorded", project = %project.slug, todo = %todo, error = %err);
            }
            return Some(Dispatched::Exhausted { todo: todo.clone() });
        }
        Err(err) if err.start_certainly_failed() => {
            tracing::warn!(event = "dispatch_start_failed", project = %project.slug, todo = %todo, error = %err);
            return None;
        }
        Err(err) => {
            if crate::keyed::report_start_finding(cx.state, runtime.name(), &err) {
                tracing::warn!(event="dispatch_pending",project=%project.slug,todo=%todo,error=%err);
            }
            return Some(Dispatched::StartUncertain { todo: todo.clone() });
        }
    };
    let binding = SessionBinding {
        title: None,
        key: started.key.clone(),
        session: started.session.clone(),
        worktree: started.worktree,
    };
    if let Err(err) = work.bindings.record_dispatch(
        project,
        todo,
        &crate::interfaces::AcceptedDispatch {
            role: bind_role.clone(),
            key: started.key,
            binding,
            occurrence,
        },
    ) {
        tracing::warn!(event="dispatch_result_pending",todo=%todo,error=%err);
        return Some(Dispatched::StartUncertain { todo: todo.clone() });
    }
    crate::interfaces::record_session_attribution(
        cx.invocation.attribution(),
        cx.home,
        started.session.clone(),
        bind_role.clone(),
        started.selection.as_ref(),
        crate::interfaces::AttributionScope::Project(project.slug.clone()),
        cx.now,
    );
    let observed_state = match workflow.assignment(project, todo) {
        Ok(Some(current)) => current.state,
        Ok(None) => return Some(Dispatched::Started { todo: todo.clone() }),
        Err(error) => {
            tracing::warn!(event="accepted_dispatch_state_unreadable",todo=%todo,error=%error);
            assignment.state.clone()
        }
    };
    if let Err(err) = Executions::new(cx.state).record(Execution {
        project: project.slug.clone(),
        todo: todo.clone(),
        role: bind_role,
        session: started.session.clone(),
        state: observed_state,
        recovery_sent: false,
        anomaly_raised: false,
    }) {
        tracing::warn!(event = "execution_unrecorded", project = %project.slug, todo = %todo, error = %err);
    }
    tracing::info!(event = "todo_dispatched", project = %project.slug, todo = %todo, session = %started.session);
    Some(Dispatched::Started { todo: todo.clone() })
}

/// Selects the next due or pending task occurrence without performing role
/// discovery, claim acquisition, or native launch.
fn select_task_occurrence(
    cx: &DispatchContext<'_>,
    project: &ProjectRef,
    candidate: &PickupCandidate,
) -> Result<Option<Timestamp>, StateError> {
    let Some(timing) = candidate.timing.as_ref() else {
        return Ok(None);
    };
    if let Some(occurrence) = crate::keyed::pending_task(
        cx.home,
        project.slug.as_str(),
        candidate.todo.as_str(),
        timing.last_fired.as_ref().map(|f| f.occurrence),
    )? {
        return Ok(Some(occurrence));
    }
    match timing::decide(timing, cx.previous_wake, cx.now, cx.tz) {
        Decision::Fire {
            occurrence,
            catch_up,
        } => {
            tracing::info!(
                event = "task_due",
                project = %project.slug,
                todo = %candidate.todo,
                occurrence = %occurrence,
                catch_up,
            );
            Ok(Some(occurrence))
        }
        Decision::NotDue | Decision::InFlight => Ok(None),
    }
}

/// Appends a start that found no model in the order, in a transaction of
/// its own; its occurrence identity keeps a repeated exhaustion in the same
/// state from appending again.
fn exhausted(
    cx: &DispatchContext<'_>,
    fleet: &dyn FleetRecord,
    stalled: &Event,
) -> Result<(), crate::executions::ObserveError> {
    let context = fleet_attention::context(cx.home, cx.now, None)?;
    cx.state.write(|tx| {
        let runnable = fleet.runnable_remains(tx, stalled.project())?;
        fleet_attention::condition(tx, &context, stalled, runnable)?;
        Ok(())
    })
}

/// The procedure declaring `role` in the selected flavor's domain
/// (`workflow.domain`); a declaration in another domain does not count.
pub fn procedure_for_role<'i>(
    index: &'i GlobalIndex,
    config: &Configuration,
    role: &RoleName,
) -> Option<&'i IndexEntry> {
    let domain = config.workflow_domain().ok()?;
    declared_in(index, domain.as_str(), role)
}

/// The procedure of `domain` declaring `role`. Dispatch launches it
/// whether or not it is still pending.
fn declared_in<'i>(
    index: &'i GlobalIndex,
    domain: &str,
    role: &RoleName,
) -> Option<&'i IndexEntry> {
    index
        .procedures_declaring(role)
        .into_iter()
        .find_map(|declared| {
            let (RoleProcedure::Delivered(entry) | RoleProcedure::Pending(entry)) = declared;
            (entry.domain == domain).then_some(entry)
        })
}

/// A task failure the runner holds and reports: its occurrence's
/// `error` outcome, the session that ran it, and whether the developer was
/// notified yet.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskFailure {
    project: ProjectSlug,
    todo: TodoSlug,
    /// The failed occurrence the hold answers.
    occurrence: String,
    session: Option<SessionRef>,
    notified: bool,
}

/// The held task failures, joined to their todos' slugs.
fn task_failures(state: &RunnerState) -> Result<Vec<TaskFailure>, StateError> {
    let loaded = state.read(|conn, path| {
        let sql = state::sql(path);
        let mut statement = conn
            .prepare(
                "SELECT f.project, t.slug, f.occurrence, f.session, f.notified
                 FROM task_failures f JOIN todos t ON t.id = f.todo_id
                 ORDER BY f.rowid",
            )
            .map_err(&sql)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            })
            .map_err(&sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(&sql)?;
        rows.into_iter()
            .map(|(project, todo, occurrence, session, notified)| {
                Ok(TaskFailure {
                    project: ProjectSlug::parse(&project).map_err(|e| state::invalid(path, e))?,
                    todo: TodoSlug::parse(&todo).map_err(|e| state::invalid(path, e))?,
                    occurrence,
                    session: session
                        .map(|s| SessionRef::parse(&s).map_err(|e| state::invalid(path, e)))
                        .transpose()?,
                    notified,
                })
            })
            .collect::<Result<Vec<_>, StateError>>()
    })?;
    Ok(loaded.unwrap_or_default())
}

/// Records `failure`, replacing an earlier one of its todo.
fn save_task_failure(state: &RunnerState, failure: &TaskFailure) -> Result<(), StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let Some(id) = state::todo_id(tx, failure.project.as_str(), failure.todo.as_str())? else {
            return Err(state::invalid(
                &path,
                format!("no local todo `{}` to hold a failure of", failure.todo),
            ));
        };
        tx.execute(
            "INSERT OR REPLACE INTO task_failures (project, todo_id, occurrence, session, notified)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                failure.project.as_str(),
                id,
                failure.occurrence,
                failure.session.as_ref().map(ToString::to_string),
                failure.notified,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Records a task failure cause through work's transaction, so its
/// notification bookkeeping and automatic hold commit together. Anomaly
/// holds have no task-failure bookkeeping.
pub fn record_task_failure(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    todo_id: &str,
    cause: &HoldCause,
) -> Result<(), StateDbError> {
    let HoldCause::TaskFailed {
        occurrence,
        session,
        ..
    } = cause
    else {
        return Ok(());
    };
    let path = state::db_path(tx);
    tx.execute(
        "INSERT OR REPLACE INTO task_failures (project, todo_id, occurrence, session, notified)
         VALUES (?1, ?2, ?3, ?4, 0)",
        params![
            project.as_str(),
            todo_id,
            occurrence.to_string(),
            session.as_ref().map(ToString::to_string),
        ],
    )
    .map_err(StateDbError::sqlite(&path))?;
    Ok(())
}

/// A task whose last firing recorded `error` is a blocker needing the
/// developer's judgment (`task-timing`, UC-TT4): the todo is held at once
/// with the task-error reason, so no further occurrence runs on its own,
/// and the failure is remembered for notification.
fn hold_failed_firing(
    cx: &DispatchContext<'_>,
    work: &WorkPorts,
    project: &ProjectRef,
    candidate: &PickupCandidate,
) {
    let Some(firing) = candidate
        .timing
        .as_ref()
        .and_then(|t| t.last_fired.as_ref())
    else {
        return;
    };
    let Some(TaskOutcome::Error { reason }) = &firing.outcome else {
        return;
    };
    let todo = &candidate.todo;
    let occurrence = firing.occurrence.to_string();
    let failures = match task_failures(cx.state) {
        Ok(failures) => failures,
        Err(err) => {
            tracing::warn!(event = "task_failures_unreadable", error = %err);
            return;
        }
    };
    if failures
        .iter()
        .any(|f| f.project == project.slug && &f.todo == todo && f.occurrence == occurrence)
    {
        return;
    }
    let session = firing.session.clone().or_else(|| {
        RoleName::parse(TASK_RUNNER_ROLE)
            .ok()
            .and_then(|role| match work.bindings.session_binding(project, todo, &role) {
                Ok(binding) => binding.map(|b| b.session),
                Err(err) => {
                    tracing::warn!(event = "task_binding_unreadable", project = %project.slug, todo = %todo, error = %err);
                    None
                }
            })
    });
    let cause = HoldCause::TaskFailed {
        reason: reason
            .clone()
            .unwrap_or_else(|| "no reason recorded".to_owned()),
        occurrence: firing.occurrence,
        session,
    };
    if let Err(err) = work.holds.set_automatic_hold(project, todo, &cause) {
        tracing::warn!(event = "task_failure_hold_failed", project = %project.slug, todo = %todo, error = %err);
        return;
    }
    tracing::warn!(event = "task_failed_held", project = %project.slug, todo = %todo, occurrence = %firing.occurrence);
}

/// Notifies each of `project`'s held task failures once its conversation
/// waits for nobody (`anomaly-notification`, "Routing contract"): a
/// session still `running` or `needs-input` holds the failure in its own
/// thread, and one that cannot be observed is retried next tick. The
/// notification references the session that ran it.
fn notify_task_failures(cx: &DispatchContext<'_>, config: &Configuration, project: &ProjectRef) {
    let mut failures = match task_failures(cx.state) {
        Ok(failures) => failures,
        Err(err) => {
            tracing::warn!(event = "task_failures_unreadable", error = %err);
            return;
        }
    };
    let sessions = Sessions::new(cx.home, config, cx.env, cx.runtimes);
    for failure in &mut failures {
        if failure.notified || failure.project != project.slug {
            continue;
        }
        let reference = match &failure.session {
            None => format!("{}/{}", project.slug, failure.todo),
            Some(session) => match sessions.alive(session) {
                Ok(Observation::State(SessionState::Running | SessionState::NeedsInput)) => {
                    tracing::debug!(event = "task_failure_in_thread", todo = %failure.todo, session = %session);
                    continue;
                }
                Ok(Observation::Unobservable(reason)) => {
                    tracing::warn!(event = "task_failure_unobservable", todo = %failure.todo, session = %session, reason);
                    continue;
                }
                Err(err) => {
                    tracing::warn!(event = "task_failure_unobservable", todo = %failure.todo, session = %session, error = %err);
                    continue;
                }
                Ok(Observation::State(_)) => session.to_string(),
            },
        };
        let deep_link = failure.session.as_ref().and_then(|session| {
            sessions
                .adapter()
                .ok()
                .and_then(|adapter| anomaly::best_effort_thread_link(adapter.as_ref(), session))
        });
        anomaly::notify(
            cx.home,
            config,
            cx.env,
            cx.company,
            &reference,
            deep_link.as_deref(),
            cx.now,
        );
        failure.notified = true;
        if let Err(err) = save_task_failure(cx.state, failure) {
            tracing::warn!(event = "task_failures_unwritable", error = %err);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test fixtures")]
    use super::*;

    #[test]
    fn dispatch_launches_the_flavors_procedure_for_a_role_even_while_it_is_pending() {
        let index: GlobalIndex = serde_yaml_ng::from_str(
            "schema_version: 2\nsnippets:\n\
             - id: other/procedure/run\n  description: Another flavor's.\n  type: procedure\n  scope: global\n  domain: other\n  path: other/procedure/run.md\n  source_project: demo\n  role: task-runner\n\
             - id: sdlc/procedure/run\n  description: The flavor's.\n  type: procedure\n  scope: global\n  domain: sdlc\n  path: sdlc/procedure/run.md\n  source_project: demo\n  role: task-runner\n  delivered_by: [run-it]\n",
        )
        .unwrap();
        let role = RoleName::parse(TASK_RUNNER_ROLE).unwrap();
        assert_eq!(declared_in(&index, "sdlc", &role), Some(&index.snippets[1]));
        assert_eq!(declared_in(&index, "absent", &role), None);
    }

    #[test]
    fn master_disabled_blocks_pickup_even_when_work_gate_was_released() {
        let cfg = AutostartConfig {
            enabled: false,
            ..AutostartConfig::default()
        };
        assert!(!autostart_admits(
            &cfg,
            AutostartPhase::Work,
            TodoKind::Change,
            true
        ));
        assert!(!autostart_admits(
            &cfg,
            AutostartPhase::Prep,
            TodoKind::Change,
            false
        ));
    }

    #[test]
    fn prep_only_admits_prep_and_blocks_unreleased_work() {
        let cfg = AutostartConfig {
            enabled: true,
            work: instrukt_core::config::AutostartPhaseConfig {
                enabled: false,
                ..Default::default()
            },
            ..AutostartConfig::default()
        };
        assert!(autostart_admits(
            &cfg,
            AutostartPhase::Prep,
            TodoKind::Change,
            false
        ));
        assert!(!autostart_admits(
            &cfg,
            AutostartPhase::Work,
            TodoKind::Change,
            false
        ));
    }

    #[test]
    fn work_gate_released_admits_work_while_master_is_enabled() {
        let cfg = AutostartConfig {
            enabled: true,
            work: instrukt_core::config::AutostartPhaseConfig {
                enabled: false,
                ..Default::default()
            },
            ..AutostartConfig::default()
        };
        assert!(autostart_admits(
            &cfg,
            AutostartPhase::Work,
            TodoKind::Change,
            true
        ));
    }

    #[test]
    fn work_only_blocks_prep_and_admits_prepared_work() {
        let cfg = AutostartConfig {
            enabled: true,
            prep: instrukt_core::config::AutostartPhaseConfig {
                enabled: false,
                ..Default::default()
            },
            ..AutostartConfig::default()
        };
        assert!(!autostart_admits(
            &cfg,
            AutostartPhase::Prep,
            TodoKind::Feature,
            false
        ));
        assert!(autostart_admits(
            &cfg,
            AutostartPhase::Work,
            TodoKind::Feature,
            false
        ));
    }

    #[test]
    fn task_run_respects_work_task_toggle() {
        let cfg = AutostartConfig {
            enabled: true,
            work: instrukt_core::config::AutostartPhaseConfig {
                task: false,
                ..Default::default()
            },
            ..AutostartConfig::default()
        };
        assert!(!autostart_admits(
            &cfg,
            AutostartPhase::Work,
            TodoKind::Task,
            false
        ));
        assert!(autostart_admits(
            &cfg,
            AutostartPhase::Prep,
            TodoKind::Task,
            false
        ));
    }
}
