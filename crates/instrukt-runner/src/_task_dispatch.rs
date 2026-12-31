//! Addressed task-execution wake and reconciliation (`task-timing`,
//! `session-continuity`): wakes an authorized task's preparing session in place
//! through `runtime_inputs` (`kind = 'task'`) without role discovery, model
//! selection, native launch, or succession.

use instrukt_core::config::{AutostartPhase, Configuration, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoId, TodoSlug};
use instrukt_core::state_db::rusqlite::params;
use jiff::Timestamp;

use crate::anomaly;
use crate::dispatch::{
    DispatchContext, Dispatched, PickupEnv, TASK_PREPARER_ROLE, autostart_admits,
    procedure_for_role,
};
use crate::events::{AppendOutcome, Event, StalledCause};
use crate::executions::{Execution, Executions};
use crate::fleet_attention;
use crate::inputs::{
    InputKind, InputOutcome, Intent, PumpGates, TaskDeliveryGate, TaskGateOutcome,
    TaskInputMetadata,
};
use crate::interfaces::{
    Assignment, FleetRecord, Lane, PickupCandidate, ProjectRef, TaskOccurrenceStanding,
    TaskPreparerStatus, TaskRunAuthorization, TaskRunReservationRequest, TaskTimingBasis, TodoKind,
    WorkInterfaceError, WorkPorts, WorkflowAssignments,
};
use crate::launch;
use crate::sessions::{Sessions, SessionsError};
use crate::state::{self, RunnerState, StateError};
use crate::timing::{self, Decision};

/// Gate shared by `dispatch_task` and `runner::deliver` (`inputs::pump_all`) to
/// verify live task standing, checkout placement, acceptance accounting, unsent
/// cancellation, and deduplicated stall reporting outside SQLite locks.
pub(crate) struct RunnerTaskGate<'a> {
    pub home: &'a Home,
    pub env: &'a Env,
    pub state: &'a RunnerState,
    pub company: Option<&'a dyn crate::interfaces::CompanyPorts>,
    pub work: &'a WorkPorts,
    pub workflow: &'a dyn WorkflowAssignments,
}

impl TaskDeliveryGate for RunnerTaskGate<'_> {
    fn check_standing(&self, meta: &TaskInputMetadata) -> TaskGateOutcome {
        let project = ProjectRef {
            slug: meta.project.clone(),
            root: meta.checkout.clone(),
        };
        let config = match Configuration::load(self.home, Some(&meta.checkout)) {
            Ok(config) => config,
            Err(err) => {
                return TaskGateOutcome::Defer {
                    reason: format!("project configuration unreadable: {err}"),
                };
            }
        };
        let autostart = match config.runner_autostart() {
            Ok(autostart) => autostart,
            Err(err) => {
                return TaskGateOutcome::Defer {
                    reason: format!("autostart configuration unreadable: {err}"),
                };
            }
        };
        if !autostart_admits(&autostart, AutostartPhase::Work, TodoKind::Task, false) {
            return TaskGateOutcome::Defer {
                reason: "task autostart is disabled".into(),
            };
        }
        let standing =
            match self
                .work
                .firings
                .task_occurrence_standing(&project, &meta.todo, meta.occurrence)
            {
                Ok(standing) => standing,
                Err(err) => {
                    tracing::warn!(
                        event = "task_standing_unreadable",
                        project = %meta.project,
                        todo = %meta.todo,
                        key = %meta.key,
                        error = %err
                    );
                    return TaskGateOutcome::Defer {
                        reason: format!("task standing unreadable: {err}"),
                    };
                }
            };
        if standing == TaskOccurrenceStanding::OutcomeRecorded {
            return TaskGateOutcome::Obsolete {
                reason: "task occurrence already has a recorded outcome".into(),
            };
        }
        let assignment = match self.workflow.assignment(&project, &meta.todo) {
            Ok(Some(assignment)) => assignment,
            Ok(None) => {
                return TaskGateOutcome::Obsolete {
                    reason: "task is no longer active or eligible".into(),
                };
            }
            Err(err) => {
                return TaskGateOutcome::Defer {
                    reason: format!("workflow assignment unreadable: {err}"),
                };
            }
        };
        if assignment.lane != Lane::TaskRun {
            return TaskGateOutcome::Obsolete {
                reason: "task is no longer in the authorized execution lane".into(),
            };
        }
        let Some(plan) = assignment.authorized_task_plan.as_ref() else {
            return TaskGateOutcome::Obsolete {
                reason: "task no longer has an approved task-plan".into(),
            };
        };
        if plan.digest != meta.plan_digest || plan.sequence != meta.plan_sequence {
            return TaskGateOutcome::Obsolete {
                reason: "authorized task-plan changed before delivery".into(),
            };
        }
        if assignment.waits_on_person {
            return TaskGateOutcome::Defer {
                reason: "task is held or waiting on a person".into(),
            };
        }
        if assignment.role_attempt_live {
            return TaskGateOutcome::Defer {
                reason: "a role attempt is still open".into(),
            };
        }
        let offered = match self
            .work
            .pickup
            .pickup_candidates(&project, &[TodoKind::Task])
        {
            Ok(candidates) => candidates,
            Err(err) => {
                return TaskGateOutcome::Defer {
                    reason: format!("pickup candidates unreadable: {err}"),
                };
            }
        };
        if let Some(candidate) = offered.iter().find(|c| c.todo == meta.todo) {
            let Some(timing) = candidate.timing.as_ref() else {
                return TaskGateOutcome::Obsolete {
                    reason: "task timing metadata is absent".into(),
                };
            };
            let Some(outstanding) = timing.outstanding.as_ref() else {
                return TaskGateOutcome::Obsolete {
                    reason: "task occurrence reservation is no longer active".into(),
                };
            };
            let auth_matches = matches!(
                &outstanding.authorization,
                TaskRunAuthorization::Authorized { plan: reserved, .. }
                    if reserved.digest == meta.plan_digest && reserved.sequence == meta.plan_sequence
            );
            if !auth_matches
                || outstanding.semantic_key != meta.key
                || outstanding.occurrence != meta.occurrence
            {
                return TaskGateOutcome::Obsolete {
                    reason: "outstanding task reservation no longer matches this wake".into(),
                };
            }
            match &timing.preparer {
                TaskPreparerStatus::Resolved { session, .. }
                    if outstanding.session.as_ref() == Some(session) =>
                {
                    TaskGateOutcome::Ready
                }
                TaskPreparerStatus::StillOpen { .. } => TaskGateOutcome::Defer {
                    reason: "preparation attempt is still open".into(),
                },
                _ => TaskGateOutcome::Obsolete {
                    reason: "preparing session evidence no longer matches this reservation".into(),
                },
            }
        } else {
            match standing {
                TaskOccurrenceStanding::OutcomeRecorded => TaskGateOutcome::Obsolete {
                    reason: "task occurrence already has a recorded outcome".into(),
                },
                TaskOccurrenceStanding::Missing => TaskGateOutcome::Obsolete {
                    reason: "task record is missing".into(),
                },
                TaskOccurrenceStanding::Inactive { status } => TaskGateOutcome::Obsolete {
                    reason: format!("task status is `{status}`"),
                },
                TaskOccurrenceStanding::ClaimedBySession => TaskGateOutcome::Defer {
                    reason: "task is currently claimed".into(),
                },
                TaskOccurrenceStanding::Active => TaskGateOutcome::Defer {
                    reason: "task prerequisites or hold defer pickup".into(),
                },
            }
        }
    }

    fn verify_project(
        &self,
        adapter: &dyn crate::runtime::RuntimeAdapter,
        meta: &TaskInputMetadata,
        thread: &crate::runtime::Thread,
    ) -> Result<(), SessionsError> {
        adapter.verify_thread_project(&meta.checkout, thread, Some(&meta.key))?;
        Ok(())
    }

    fn on_accepted(
        &self,
        meta: &TaskInputMetadata,
        target: &SessionRef,
        _now: Timestamp,
    ) -> Result<(), SessionsError> {
        let project = ProjectRef {
            slug: meta.project.clone(),
            root: meta.checkout.clone(),
        };
        if let Err(err) =
            self.work
                .firings
                .record_firing_started(&project, &meta.todo, meta.occurrence, target)
        {
            match self
                .work
                .firings
                .task_occurrence_standing(&project, &meta.todo, meta.occurrence)
            {
                Ok(TaskOccurrenceStanding::OutcomeRecorded) => return Ok(()),
                Ok(_) => return Err(SessionsError::Refused(err.to_string())),
                Err(read_err) => {
                    tracing::warn!(
                        event = "task_standing_unreadable",
                        project = %meta.project,
                        todo = %meta.todo,
                        key = %meta.key,
                        error = %read_err
                    );
                    return Err(SessionsError::Refused(err.to_string()));
                }
            }
        }
        let observed_state = match self.workflow.assignment(&project, &meta.todo) {
            Ok(Some(current)) => current.state,
            Ok(None) => return Ok(()),
            Err(error) => {
                tracing::warn!(
                    event = "accepted_task_state_unreadable",
                    todo = %meta.todo,
                    error = %error
                );
                meta.workflow_state.clone()
            }
        };
        if let Err(err) = Executions::new(self.state).record(Execution {
            project: meta.project.clone(),
            todo: meta.todo.clone(),
            role: meta.role.clone(),
            session: target.clone(),
            state: observed_state,
            recovery_sent: false,
            anomaly_raised: false,
            absence: Default::default(),
        }) {
            tracing::warn!(
                event = "execution_unrecorded",
                project = %meta.project,
                todo = %meta.todo,
                error = %err
            );
        }
        Ok(())
    }

    fn cancel_unsent(&self, meta: &TaskInputMetadata, reason: &str) -> Result<bool, SessionsError> {
        let project = ProjectRef {
            slug: meta.project.clone(),
            root: meta.checkout.clone(),
        };
        cancel_unsent_reservation(self.work, &project, &meta.todo, &meta.key, reason)
            .map_err(|e| SessionsError::Refused(e.to_string()))
    }

    fn on_obstructed(
        &self,
        meta: &TaskInputMetadata,
        target: &SessionRef,
        cause: StalledCause,
        reason: &str,
        now: Timestamp,
    ) {
        let project = ProjectRef {
            slug: meta.project.clone(),
            root: meta.checkout.clone(),
        };
        // Retaining the wake's recorded workflow_state when live workflow state
        // cannot be read ensures the durable obstruction attention event is
        // still recorded rather than lost behind a secondary read failure.
        let workflow_state = match self.workflow.assignment(&project, &meta.todo) {
            Ok(Some(assignment)) => assignment.state,
            Ok(None) => meta.workflow_state.clone(),
            Err(error) => {
                tracing::warn!(
                    event = "obstructed_task_state_unreadable",
                    project = %meta.project,
                    todo = %meta.todo,
                    error = %error
                );
                meta.workflow_state.clone()
            }
        };
        // Fall back to global configuration for operator notification settings
        // when the project configuration is unreadable, and still record the
        // durable attention event even if neither configuration loads.
        let config = match Configuration::load(self.home, Some(&meta.checkout)) {
            Ok(config) => Some(config),
            Err(project_err) => {
                tracing::warn!(
                    event = "obstructed_task_config_unreadable",
                    project = %meta.project,
                    todo = %meta.todo,
                    error = %project_err
                );
                match Configuration::load_global(self.home) {
                    Ok(config) => Some(config),
                    Err(global_err) => {
                        tracing::warn!(
                            event = "obstructed_task_global_config_unreadable",
                            project = %meta.project,
                            todo = %meta.todo,
                            error = %global_err
                        );
                        None
                    }
                }
            }
        };
        raise_task_stalled(&TaskStall {
            home: self.home,
            config: config.as_ref(),
            env: self.env,
            state: self.state,
            company: self.company,
            fleet: self.work.fleet.as_ref(),
            project: &meta.project,
            todo: &meta.todo,
            session: Some(target.clone()),
            workflow_state,
            cause,
            reason,
            now,
        });
    }
}

struct TaskStall<'a> {
    home: &'a Home,
    config: Option<&'a Configuration>,
    env: &'a Env,
    state: &'a RunnerState,
    company: Option<&'a dyn crate::interfaces::CompanyPorts>,
    fleet: &'a dyn FleetRecord,
    project: &'a ProjectSlug,
    todo: &'a TodoSlug,
    session: Option<SessionRef>,
    workflow_state: String,
    cause: StalledCause,
    reason: &'a str,
    now: Timestamp,
}

/// Raises a deduplicated `runner.attention.execution_stalled` event for a task
/// obstruction (even when no claim holder exists), logging a WARN and notifying
/// only when the condition is newly appended.
fn raise_task_stalled(stall: &TaskStall<'_>) {
    let TaskStall {
        home,
        config,
        env,
        state,
        company,
        fleet,
        project,
        todo,
        session,
        workflow_state,
        cause,
        reason,
        now,
    } = stall;
    let stalled = Event::AttentionExecutionStalled {
        project: (*project).clone(),
        todo: (*todo).clone(),
        session: session.clone(),
        workflow_state: workflow_state.clone(),
        cause: *cause,
        model_order: Vec::new(),
    };
    let appended = (|| -> Result<AppendOutcome, crate::executions::ObserveError> {
        let context = fleet_attention::context(home, *now, None)?;
        state.write(|tx| {
            let runnable = fleet.runnable_remains(tx, stalled.project())?;
            Ok(fleet_attention::condition(
                tx, &context, &stalled, runnable,
            )?)
        })
    })();
    match appended {
        Ok(AppendOutcome::Appended) => {
            tracing::warn!(
                event = "task_execution_obstructed",
                project = %project,
                todo = %todo,
                session = ?session,
                cause = ?cause,
                reason = *reason,
            );
            if let Some(config) = config {
                let reference = session
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("{project}/{todo}"));
                anomaly::notify(home, config, env, *company, &reference, None, *now);
            } else {
                tracing::warn!(
                    event = "task_stall_notification_skipped",
                    project = %project,
                    todo = %todo,
                    "task stall attention was recorded without operator notification because configuration was unreadable",
                );
            }
        }
        Ok(_) => {
            tracing::debug!(
                event = "task_execution_obstructed_unchanged",
                project = %project,
                todo = %todo,
                session = ?session,
                cause = ?cause,
                reason = *reason,
            );
        }
        Err(err) => {
            tracing::warn!(
                event = "attention_unrecorded",
                project = %project,
                todo = %todo,
                error = %err
            );
        }
    }
}

fn cancel_unsent_reservation(
    work: &WorkPorts,
    project: &ProjectRef,
    todo: &TodoSlug,
    key: &str,
    reason: &str,
) -> Result<bool, WorkInterfaceError> {
    match work
        .bindings
        .cancel_unsent_task_run(project, todo, key, reason)
    {
        Ok(true) => Ok(true),
        Ok(false) => {
            tracing::warn!(
                event = "unstarted_task_reservation_retained",
                project = %project.slug,
                todo = %todo,
                key = %key,
                reason = "reservation already started or claimed",
            );
            Ok(false)
        }
        Err(error) => {
            tracing::warn!(
                event = "unstarted_task_reservation_retained",
                project = %project.slug,
                todo = %todo,
                key = %key,
                error = %error,
            );
            Err(error)
        }
    }
}

struct TaskWakeToRetain<'a> {
    target: &'a SessionRef,
    todo_id: &'a TodoId,
    todo: &'a TodoSlug,
    key: &'a str,
    occurrence: Timestamp,
    role: &'a RoleName,
    plan: &'a crate::interfaces::AuthorizedTaskPlan,
    workflow_state: &'a str,
}

enum RetainOutcome {
    Retained,
    Refused(String),
    Uncertain,
}

fn retain_task_wake(
    cx: &DispatchContext<'_>,
    project: &ProjectRef,
    procedure: &instrukt_core::index::IndexEntry,
    wake: &TaskWakeToRetain<'_>,
) -> RetainOutcome {
    let brief = task_assignment_brief(
        wake.todo_id,
        &wake.plan.digest,
        wake.plan.sequence,
        wake.occurrence,
    );
    let message =
        match launch::compose_assignment(procedure, Some(wake.todo.as_str()), Some(&brief)) {
            Ok(message) => message,
            Err(err) => {
                tracing::warn!(
                    event = "task_assignment_refused",
                    project = %project.slug,
                    todo = %wake.todo,
                    error = %err
                );
                return RetainOutcome::Refused(err.to_string());
            }
        };
    let meta = TaskInputMetadata {
        project: project.slug.clone(),
        checkout: project.root.clone(),
        todo_id: wake.todo_id.clone(),
        todo: wake.todo.clone(),
        key: wake.key.to_owned(),
        occurrence: wake.occurrence,
        role: wake.role.clone(),
        plan_digest: wake.plan.digest.clone(),
        plan_sequence: wake.plan.sequence,
        workflow_state: wake.workflow_state.to_owned(),
    };
    let meta_json = match serde_json::to_string(&meta) {
        Ok(json) => json,
        Err(err) => {
            tracing::warn!(
                event = "task_meta_serialize_failed",
                project = %project.slug,
                todo = %wake.todo,
                error = %err
            );
            return RetainOutcome::Uncertain;
        }
    };
    let occ_str = wake.occurrence.to_string();
    if let Err(err) = cx.state.write::<_, StateError>(|tx| {
        crate::inputs::retain_task(
            tx,
            wake.target,
            &crate::inputs::Entry {
                id: wake.key,
                kind: InputKind::Task,
                assignment: Some(&meta_json),
                source_at: Some(&occ_str),
                arrived_at: cx.now,
                intent: Intent::Entry,
                content: &message,
            },
        )
    }) {
        tracing::warn!(
            event = "task_input_retain_failed",
            project = %project.slug,
            todo = %wake.todo,
            error = %err
        );
        return RetainOutcome::Uncertain;
    }
    RetainOutcome::Retained
}

struct TaskPumpTarget<'a> {
    project: &'a ProjectSlug,
    todo: &'a TodoSlug,
    session: &'a SessionRef,
    key: &'a str,
    occurrence: Timestamp,
    reconciling: bool,
}

fn pump_and_classify_task_wake(
    cx: &DispatchContext<'_>,
    adapter: &dyn crate::runtime::RuntimeAdapter,
    work: &WorkPorts,
    task_gate: &RunnerTaskGate<'_>,
    target: &TaskPumpTarget<'_>,
) -> Option<Dispatched> {
    let TaskPumpTarget {
        project,
        todo,
        session,
        key,
        occurrence,
        reconciling,
    } = *target;
    let pump_res = crate::inputs::pump(
        cx.invocation,
        adapter,
        Some(work.bindings.as_ref()),
        PumpGates {
            mention: None,
            task: Some(task_gate),
        },
        session,
        cx.now,
    );
    match crate::inputs::outcome(cx.state, session, key) {
        Ok(InputOutcome::Accepted | InputOutcome::Entered) => {
            if !reconciling {
                tracing::info!(
                    event = "todo_dispatched",
                    project = %project,
                    todo = %todo,
                    session = %session,
                    occurrence = %occurrence,
                );
            }
            Some(Dispatched::Started { todo: todo.clone() })
        }
        Ok(InputOutcome::Failed) => None,
        Ok(InputOutcome::Pending) if pump_res.is_ok() => None,
        Ok(InputOutcome::Pending | InputOutcome::Unconfirmed | InputOutcome::SetAside) => {
            if let Err(error) = pump_res {
                let event = if reconciling {
                    "task_reconcile_pending"
                } else {
                    "task_delivery_pending"
                };
                tracing::warn!(event = event, project = %project, todo = %todo, key = %key, error = %error);
            }
            Some(Dispatched::StartUncertain { todo: todo.clone() })
        }
        Err(error) => {
            tracing::warn!(
                event = "task_outcome_unreadable",
                project = %project,
                todo = %todo,
                key = %key,
                error = %error
            );
            if let Err(pump_err) = pump_res {
                tracing::warn!(
                    event = "task_delivery_pending",
                    project = %project,
                    todo = %todo,
                    key = %key,
                    error = %pump_err
                );
            }
            Some(Dispatched::StartUncertain { todo: todo.clone() })
        }
    }
}

fn task_assignment_brief(
    todo_id: &TodoId,
    plan_digest: &str,
    plan_sequence: u64,
    occurrence: Timestamp,
) -> String {
    format!(
        "todo_id: {todo_id}\ntask_plan_digest: {plan_digest}\ntask_plan_sequence: {plan_sequence}\noccurrence: {occurrence}"
    )
}

/// Whether a refused task reservation leaves an eligible task obstructed
/// rather than reflecting a concurrent hold, claim, withdrawal, or plan
/// change between pickup selection and reservation commit.
fn reservation_refusal_obstructs(
    work: &WorkPorts,
    workflow: &dyn WorkflowAssignments,
    project: &ProjectRef,
    todo: &TodoSlug,
    occurrence: Timestamp,
) -> bool {
    let standing_eligible = match work
        .firings
        .task_occurrence_standing(project, todo, occurrence)
    {
        Ok(TaskOccurrenceStanding::Active) => true,
        Ok(_) => false,
        Err(_) => true,
    };
    if !standing_eligible {
        return false;
    }
    match workflow.assignment(project, todo) {
        Ok(Some(current)) => current.lane == Lane::TaskRun && !current.waits_on_person,
        Ok(None) => false,
        Err(_) => true,
    }
}

/// Wakes an authorized task's preparing session in place via addressed delivery
/// (`runtime_inputs` `kind = 'task'`) without role discovery, model selection,
/// claim redirection, native launch, or succession.
pub(crate) fn dispatch_task(
    cx: &DispatchContext<'_>,
    env: &PickupEnv<'_>,
    candidate: &PickupCandidate,
    assignment: &Assignment,
) -> Option<Dispatched> {
    let PickupEnv {
        config,
        work,
        workflow,
        index,
        project,
        ..
    } = *env;
    let todo = &candidate.todo;
    let timing = candidate.timing.as_ref()?;
    let plan = assignment.authorized_task_plan.as_ref()?;
    let stall = |session: Option<SessionRef>, cause: StalledCause, reason: &str| {
        raise_task_stalled(&TaskStall {
            home: cx.home,
            config: Some(config),
            env: cx.env,
            state: cx.state,
            company: cx.company,
            fleet: work.fleet.as_ref(),
            project: &project.slug,
            todo,
            session,
            workflow_state: assignment.state.clone(),
            cause,
            reason,
            now: cx.now,
        });
    };

    // Block rollout/upgrade legacy in-flight or unaccepted native task launches
    // without launching any replacement executor or starting a parallel run.
    let legacy_pending = match crate::keyed::pending_task(
        cx.home,
        project.slug.as_str(),
        todo.as_str(),
        timing.last_fired.as_ref().map(|f| f.occurrence),
    ) {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(event = "task_start_unreadable", todo = %todo, error = %error);
            return Some(Dispatched::StartUncertain { todo: todo.clone() });
        }
    };
    if legacy_pending
        || timing
            .outstanding
            .as_ref()
            .is_some_and(|o| o.authorization == TaskRunAuthorization::PriorExecutor)
    {
        let legacy_session = timing.outstanding.as_ref().and_then(|o| o.session.clone());
        stall(
            legacy_session,
            StalledCause::Stopped,
            "legacy native task launch is unresolved; reconcile it before running the task",
        );
        return Some(Dispatched::StartUncertain { todo: todo.clone() });
    }

    let sessions = Sessions::new(cx.home, config, cx.env, cx.runtimes);
    let adapter = match sessions.adapter() {
        Ok(adapter) => adapter,
        Err(error) => {
            tracing::warn!(event = "runtime_not_chosen", todo = %todo, error = %error);
            return None;
        }
    };
    let task_gate = RunnerTaskGate {
        home: cx.home,
        env: cx.env,
        state: cx.state,
        company: cx.company,
        work,
        workflow,
    };

    // Reconcile any outstanding reservation before selecting a new occurrence.
    if let Some(outstanding) = timing.outstanding.as_ref() {
        let Some(target) = outstanding.session.as_ref() else {
            stall(
                None,
                StalledCause::Stopped,
                "outstanding task reservation has no bound preparing session",
            );
            return Some(Dispatched::StartUncertain { todo: todo.clone() });
        };
        let has_retained = match cx.state.read(|conn, path| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_inputs WHERE runtime=?1 AND session=?2 AND input_id=?3 AND kind='task')",
                params![
                    target.runtime.as_str(),
                    target.id.as_str(),
                    &outstanding.semantic_key,
                ],
                |r| r.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        }) {
            Ok(Some(exists)) => exists,
            Ok(None) => false,
            Err(error) => {
                tracing::warn!(
                    event = "task_input_read_failed",
                    project = %project.slug,
                    todo = %todo,
                    key = %outstanding.semantic_key,
                    error = %error
                );
                return Some(Dispatched::StartUncertain { todo: todo.clone() });
            }
        };
        if !has_retained {
            let matches_current = matches!(
                &outstanding.authorization,
                TaskRunAuthorization::Authorized { plan: reserved, .. } if reserved == plan
            ) && matches!(
                &timing.preparer,
                TaskPreparerStatus::Resolved { session, .. } if session == target
            );
            if !matches_current {
                return match cancel_unsent_reservation(
                    work,
                    project,
                    todo,
                    &outstanding.semantic_key,
                    "superseded before wake retention",
                ) {
                    Ok(true) => None,
                    Ok(false) | Err(_) => Some(Dispatched::StartUncertain { todo: todo.clone() }),
                };
            }
            let prep_role = RoleName::parse(TASK_PREPARER_ROLE).ok()?;
            let Some(procedure) = procedure_for_role(index, config, &prep_role) else {
                stall(
                    Some(target.clone()),
                    StalledCause::NeverStarted,
                    "selected workflow flavor publishes no task-preparer procedure",
                );
                return None;
            };
            match retain_task_wake(
                cx,
                project,
                procedure,
                &TaskWakeToRetain {
                    target,
                    todo_id: &timing.todo_id,
                    todo,
                    key: &outstanding.semantic_key,
                    occurrence: outstanding.occurrence,
                    role: &outstanding.role,
                    plan,
                    workflow_state: &assignment.state,
                },
            ) {
                RetainOutcome::Retained => {}
                RetainOutcome::Refused(_) => return None,
                RetainOutcome::Uncertain => {
                    return Some(Dispatched::StartUncertain { todo: todo.clone() });
                }
            }
        }
        return pump_and_classify_task_wake(
            cx,
            adapter.as_ref(),
            work,
            &task_gate,
            &TaskPumpTarget {
                project: &project.slug,
                todo,
                session: target,
                key: &outstanding.semantic_key,
                occurrence: outstanding.occurrence,
                reconciling: true,
            },
        );
    }

    if !cx
        .host_admission
        .admit_new_work(&project.slug, todo, assignment.autostart_phase)
    {
        return None;
    }

    let (occurrence, catch_up) = match timing::decide(timing, cx.previous_wake, cx.now, cx.tz) {
        Decision::Fire {
            occurrence,
            catch_up,
        } => (occurrence, catch_up),
        Decision::NotDue | Decision::InFlight => return None,
    };

    // Verify unambiguous preparing session identity only once an occurrence is due.
    let (writer, writer_role) = match &timing.preparer {
        TaskPreparerStatus::Resolved { session, role } => (session.clone(), role.clone()),
        TaskPreparerStatus::StillOpen { .. } => return None,
        TaskPreparerStatus::Missing { reason } | TaskPreparerStatus::Conflicting { reason } => {
            stall(None, StalledCause::NeverStarted, reason);
            return None;
        }
        TaskPreparerStatus::WrongRuntime {
            session,
            expected_runtime,
        } => {
            stall(
                Some(session.clone()),
                StalledCause::NeverStarted,
                &format!(
                    "preparing session `{session}` belongs to another runtime than `{expected_runtime}`"
                ),
            );
            return None;
        }
    };

    tracing::info!(
        event = "task_due",
        project = %project.slug,
        todo = %todo,
        occurrence = %occurrence,
        catch_up,
    );

    let prep_role = RoleName::parse(TASK_PREPARER_ROLE).ok()?;
    let Some(procedure) = procedure_for_role(index, config, &prep_role) else {
        tracing::warn!(
            event = "no_procedure_for_role",
            project = %project.slug,
            todo = %todo,
            role = %prep_role,
            "no procedure of the selected flavor's domain declares this role"
        );
        stall(
            Some(writer),
            StalledCause::NeverStarted,
            "selected workflow flavor publishes no task-preparer procedure",
        );
        return None;
    };

    let bind_role = writer_role.unwrap_or(prep_role);
    let reserved = match work.bindings.reserve_task_run(
        project,
        todo,
        &TaskRunReservationRequest {
            occurrence,
            writer: writer.clone(),
            role: bind_role.clone(),
            plan: plan.clone(),
            timing_basis: TaskTimingBasis::from_schedule(timing.schedule.as_ref()),
        },
    ) {
        Ok(reserved) => reserved,
        Err(WorkInterfaceError::Refused { reason }) => {
            if reservation_refusal_obstructs(work, workflow, project, todo, occurrence) {
                stall(Some(writer), StalledCause::NeverStarted, &reason);
            } else {
                tracing::warn!(event = "task_reservation_pending", todo = %todo, error = %reason);
            }
            return None;
        }
        Err(error) => {
            tracing::warn!(event = "task_reservation_pending", todo = %todo, error = %error);
            return Some(Dispatched::StartUncertain { todo: todo.clone() });
        }
    };

    match retain_task_wake(
        cx,
        project,
        procedure,
        &TaskWakeToRetain {
            target: &writer,
            todo_id: &reserved.todo_id,
            todo,
            key: &reserved.key,
            occurrence: reserved.occurrence,
            role: &reserved.role,
            plan,
            workflow_state: &assignment.state,
        },
    ) {
        RetainOutcome::Retained => {}
        RetainOutcome::Refused(reason) => {
            return match cancel_unsent_reservation(
                work,
                project,
                todo,
                &reserved.key,
                &format!("assignment composition refused: {reason}"),
            ) {
                Ok(true) => None,
                Ok(false) | Err(_) => Some(Dispatched::StartUncertain { todo: todo.clone() }),
            };
        }
        RetainOutcome::Uncertain => {
            return Some(Dispatched::StartUncertain { todo: todo.clone() });
        }
    }

    pump_and_classify_task_wake(
        cx,
        adapter.as_ref(),
        work,
        &task_gate,
        &TaskPumpTarget {
            project: &project.slug,
            todo,
            session: &writer,
            key: &reserved.key,
            occurrence: reserved.occurrence,
            reconciling: false,
        },
    )
}
