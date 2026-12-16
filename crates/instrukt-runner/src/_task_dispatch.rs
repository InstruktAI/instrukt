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
    WorkPorts, WorkflowAssignments,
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
        self.work
            .bindings
            .cancel_unsent_task_run(&project, &meta.todo, &meta.key, reason)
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
        let workflow_state = self
            .workflow
            .assignment(&project, &meta.todo)
            .ok()
            .flatten()
            .map(|a| a.state)
            .unwrap_or_else(|| meta.workflow_state.clone());
        let config = Configuration::load(self.home, Some(&meta.checkout))
            .or_else(|_| Configuration::load_global(self.home));
        raise_task_stalled(&TaskStall {
            home: self.home,
            config: config.ok().as_ref(),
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
/// obstruction (even when no claim holder exists) and notifies only when the
/// condition is newly appended.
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
    tracing::warn!(
        event = "task_execution_obstructed",
        project = %project,
        todo = %todo,
        session = ?session,
        cause = ?cause,
        reason = *reason,
    );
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
            if let Some(config) = config {
                let reference = session
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("{project}/{todo}"));
                anomaly::notify(home, config, env, *company, &reference, None, *now);
            }
        }
        Ok(_) => {}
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
        Ok(pending) => pending.is_some(),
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
        let has_retained = cx
            .state
            .read(|conn, path| {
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
            })
            .ok()
            .flatten()
            .unwrap_or(false);
        if !has_retained {
            let matches_current = matches!(
                &outstanding.authorization,
                TaskRunAuthorization::Authorized { plan: reserved, .. } if reserved == plan
            ) && matches!(
                &timing.preparer,
                TaskPreparerStatus::Resolved { session, .. } if session == target
            );
            if !matches_current {
                let _ = work.bindings.cancel_unsent_task_run(
                    project,
                    todo,
                    &outstanding.semantic_key,
                    "superseded before wake retention",
                );
                return None;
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
            let brief = task_assignment_brief(
                &timing.todo_id,
                &plan.digest,
                plan.sequence,
                outstanding.occurrence,
            );
            let message = match launch::compose_assignment(
                procedure,
                Some(todo.as_str()),
                Some(&brief),
            ) {
                Ok(message) => message,
                Err(err) => {
                    tracing::warn!(event = "task_assignment_refused", todo = %todo, error = %err);
                    return None;
                }
            };
            let meta = TaskInputMetadata {
                project: project.slug.clone(),
                checkout: project.root.clone(),
                todo_id: timing.todo_id.clone(),
                todo: todo.clone(),
                key: outstanding.semantic_key.clone(),
                occurrence: outstanding.occurrence,
                role: outstanding.role.clone(),
                plan_digest: plan.digest.clone(),
                plan_sequence: plan.sequence,
                workflow_state: assignment.state.clone(),
            };
            let meta_json = serde_json::to_string(&meta).ok()?;
            let occ_str = outstanding.occurrence.to_string();
            if let Err(err) = cx.state.write::<_, StateError>(|tx| {
                crate::inputs::retain_task(
                    tx,
                    target,
                    &crate::inputs::Entry {
                        id: &outstanding.semantic_key,
                        kind: InputKind::Task,
                        assignment: Some(&meta_json),
                        source_at: Some(&occ_str),
                        arrived_at: cx.now,
                        intent: Intent::Entry,
                        content: &message,
                    },
                )
            }) {
                tracing::warn!(event = "task_input_retain_failed", todo = %todo, error = %err);
                return Some(Dispatched::StartUncertain { todo: todo.clone() });
            }
        }
        let pump_res = crate::inputs::pump(
            cx.invocation,
            adapter.as_ref(),
            Some(work.bindings.as_ref()),
            PumpGates {
                mention: None,
                task: Some(&task_gate),
            },
            target,
            cx.now,
        );
        return match crate::inputs::outcome(cx.state, target, &outstanding.semantic_key) {
            Ok(InputOutcome::Accepted | InputOutcome::Entered) => {
                Some(Dispatched::Started { todo: todo.clone() })
            }
            Ok(InputOutcome::Failed) => None,
            Ok(InputOutcome::Pending) if pump_res.is_ok() => None,
            _ => {
                if let Err(error) = pump_res {
                    tracing::warn!(event = "task_reconcile_pending", todo = %todo, error = %error);
                }
                Some(Dispatched::StartUncertain { todo: todo.clone() })
            }
        };
    }

    // Verify unambiguous preparing session identity.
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

    let occurrence = match timing::decide(timing, cx.previous_wake, cx.now, cx.tz) {
        Decision::Fire {
            occurrence,
            catch_up,
        } => {
            tracing::info!(
                event = "task_due",
                project = %project.slug,
                todo = %todo,
                occurrence = %occurrence,
                catch_up,
            );
            occurrence
        }
        Decision::NotDue | Decision::InFlight => return None,
    };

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
        Err(error) => {
            tracing::warn!(event = "task_reservation_pending", todo = %todo, error = %error);
            return Some(Dispatched::StartUncertain { todo: todo.clone() });
        }
    };

    let brief = task_assignment_brief(
        &reserved.todo_id,
        &plan.digest,
        plan.sequence,
        reserved.occurrence,
    );
    let message = match launch::compose_assignment(procedure, Some(todo.as_str()), Some(&brief)) {
        Ok(message) => message,
        Err(err) => {
            tracing::warn!(event = "task_assignment_refused", project = %project.slug, todo = %todo, error = %err);
            let _ = work.bindings.cancel_unsent_task_run(
                project,
                todo,
                &reserved.key,
                &format!("assignment composition refused: {err}"),
            );
            return None;
        }
    };

    let meta = TaskInputMetadata {
        project: project.slug.clone(),
        checkout: project.root.clone(),
        todo_id: reserved.todo_id.clone(),
        todo: todo.clone(),
        key: reserved.key.clone(),
        occurrence: reserved.occurrence,
        role: reserved.role.clone(),
        plan_digest: plan.digest.clone(),
        plan_sequence: plan.sequence,
        workflow_state: assignment.state.clone(),
    };
    let meta_json = match serde_json::to_string(&meta) {
        Ok(json) => json,
        Err(err) => {
            tracing::warn!(event = "task_meta_serialize_failed", todo = %todo, error = %err);
            return Some(Dispatched::StartUncertain { todo: todo.clone() });
        }
    };
    let occ_str = reserved.occurrence.to_string();
    if let Err(err) = cx.state.write::<_, StateError>(|tx| {
        crate::inputs::retain_task(
            tx,
            &writer,
            &crate::inputs::Entry {
                id: &reserved.key,
                kind: InputKind::Task,
                assignment: Some(&meta_json),
                source_at: Some(&occ_str),
                arrived_at: cx.now,
                intent: Intent::Entry,
                content: &message,
            },
        )
    }) {
        tracing::warn!(event = "task_input_retain_failed", todo = %todo, error = %err);
        return Some(Dispatched::StartUncertain { todo: todo.clone() });
    }

    let pump_res = crate::inputs::pump(
        cx.invocation,
        adapter.as_ref(),
        Some(work.bindings.as_ref()),
        PumpGates {
            mention: None,
            task: Some(&task_gate),
        },
        &writer,
        cx.now,
    );
    match crate::inputs::outcome(cx.state, &writer, &reserved.key) {
        Ok(InputOutcome::Accepted | InputOutcome::Entered) => {
            tracing::info!(
                event = "todo_dispatched",
                project = %project.slug,
                todo = %todo,
                session = %writer,
                occurrence = %reserved.occurrence,
            );
            Some(Dispatched::Started { todo: todo.clone() })
        }
        Ok(InputOutcome::Pending) if pump_res.is_ok() => None,
        _ => {
            if let Err(error) = pump_res {
                tracing::warn!(event = "task_delivery_pending", project = %project.slug, todo = %todo, error = %error);
            }
            Some(Dispatched::StartUncertain { todo: todo.clone() })
        }
    }
}
