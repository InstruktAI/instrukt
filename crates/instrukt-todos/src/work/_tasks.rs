//! Task-continuity domain ownership inside work (`todos`, `task-timing`,
//! `session-continuity`): preparer resolution, occurrence reservation and
//! cancellation, converged start validation, task-standing queries, and active
//! task-binding views for execution observation.

use std::convert::Infallible;

use instrukt_core::ids::{RoleName, RuntimeName, SessionRef, TodoSlug};
use instrukt_core::machine::MachineId;
use instrukt_runner::interfaces::{
    ActiveSessionBinding, ActiveTaskBinding, AssignmentKind, AuthorizedTaskPlan, Firing,
    OutstandingTaskRun, ProjectRef, ReservedTaskRun, TaskOccurrenceStanding, TaskOutcome,
    TaskPreparerStatus, TaskRunAuthorization, TaskRunReservationRequest, TaskSchedule, TaskTiming,
    TodoKind, WorkInterfaceError,
};
use jiff::Timestamp;

use super::_error::WorkError;
use super::_model::{Attempt, Binding, Claim, TodoRecord};
use super::_ports::{admitted, expand, to_evidence};
use super::_session::Session;
use super::_stamps::{firings, has_outcome};
use super::Work;
use crate::evidence::{Actor, StampFact, StampRecord, TaskResult, TodoStatus, artifact_names};
use crate::workflow::PrerequisiteStanding;

/// Whether `attempt` is a pre-change `PriorExecutor` task binding whose
/// occurrence already carries a matching terminal `TaskOutcome` stamp.
///
/// Pre-v59 task executions recorded `TaskOutcome` without populating
/// `released_at` on the `AssignmentKind::Task` binding; a matching outcome
/// closes that legacy binding as consumed.
pub(crate) fn is_completed_prior_executor_attempt(
    attempt: &Attempt,
    stamps: &[StampRecord],
) -> bool {
    attempt.assignment == AssignmentKind::Task
        && attempt.task_run == Some(TaskRunAuthorization::PriorExecutor)
        && attempt.occurrence.is_some_and(|occ| {
            stamps.iter().any(
                |s| matches!(&s.fact, StampFact::TaskOutcome { occurrence: o, .. } if *o == occ),
            )
        })
}

/// Whether `binding` is an open (unreleased and unconsumed) task assignment.
pub(super) fn is_open_task_binding(record: &TodoRecord, binding: &Binding) -> bool {
    binding.attempt.assignment == AssignmentKind::Task
        && binding.attempt.released_at.is_none()
        && !is_completed_prior_executor_attempt(&binding.attempt, &record.stamps)
}

/// Verifies current human approval for `record`'s `task-plan` and returns the
/// authorized plan identity. Single owner across task reservation and start.
pub(super) fn require_task_approval(record: &TodoRecord) -> Result<AuthorizedTaskPlan, WorkError> {
    let evidence = to_evidence(record.clone(), Vec::new());
    crate::workflow::authorized_task_plan(&evidence).ok_or_else(|| {
        WorkError::refused(format!(
            "task approval is required before starting a task firing; record it with `instrukt todo stamp {} --task-approved --by human`",
            record.slug
        ))
    })
}

/// Checks inside an open work `Session` that every expanded prerequisite of
/// `record` satisfies `workflow`'s prerequisite standing (`Delivered`).
pub(super) fn require_prerequisites_delivered(
    s: &Session<'_>,
    record: &TodoRecord,
) -> Result<(), WorkError> {
    let prereqs = expand(s, record);
    let Ok(checked) = crate::workflow::standings(&prereqs, |slug| {
        Ok::<_, Infallible>(
            s.find(slug, true)
                .map(|i| to_evidence(s.items[i].record.clone(), Vec::new())),
        )
    });
    for (slug, standing) in checked {
        match standing {
            PrerequisiteStanding::Delivered => {}
            PrerequisiteStanding::EmptyHolder => {
                return Err(WorkError::refused(format!(
                    "prerequisite group `{slug}` has no child todos delivered yet"
                )));
            }
            PrerequisiteStanding::Undelivered | PrerequisiteStanding::NotFound => {
                return Err(WorkError::refused(format!(
                    "prerequisite `{slug}` is not delivered yet"
                )));
            }
        }
    }
    Ok(())
}

/// Assigns `record`'s execution claim to `session` on `machine` when starting a
/// task firing (upgrading this computer's unassigned runner claim or recording
/// a fresh session claim).
pub(super) fn assign_task_start_claim(
    record: &mut TodoRecord,
    machine: &MachineId,
    session: &SessionRef,
    now: Timestamp,
) {
    match &mut record.claim {
        Some(claim) if &claim.machine == machine && claim.session.is_none() => {
            claim.session = Some(session.clone());
        }
        None => {
            record.claim = Some(Claim {
                machine: machine.clone(),
                session: Some(session.clone()),
                at: now,
            });
        }
        _ => {}
    }
}

/// Validated decision of the single shared task-firing-start owner check
/// (`record_firing_started` and CLI `--task-firing-started`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedTaskStart {
    pub occurrence: Timestamp,
    pub role: Option<RoleName>,
    pub already_recorded: bool,
}

/// Converged owner check for starting a task firing. Verifies task kind,
/// active unheld status, no withdrawal, delivered prerequisites, current human
/// task-plan approval, exact preparer identity, claim ownership, and matching
/// outstanding reservation / non-stale occurrence.
pub(super) fn validate_task_run_start(
    s: &Session<'_>,
    index: usize,
    caller: &SessionRef,
    requested_occurrence: Option<Timestamp>,
) -> Result<ValidatedTaskStart, WorkError> {
    let record = &s.items[index].record;
    if record.kind != TodoKind::Task {
        return Err(WorkError::refused(format!(
            "task firings and outcomes are recorded on tasks; `{}` is a {}",
            record.slug, record.kind
        )));
    }
    let stale = |why: &str| {
        WorkError::refused(format!(
            "this firing start is stale: {why}; a start is recorded for the current occurrence only"
        ))
    };
    let all_firings = firings(record);
    if let Some(occ) = requested_occurrence {
        if has_outcome(record, occ) {
            return Err(stale("that occurrence already has its outcome"));
        }
        if all_firings.iter().any(|f| f.occurrence > occ) {
            return Err(stale("a later occurrence has started since"));
        }
    }
    let approved = require_task_approval(record)?;
    s.refuse_withdrawing(index)?;
    if record.status != TodoStatus::Active {
        return Err(WorkError::refused(format!(
            "only active tasks can start a firing; `{}` is not active",
            record.slug
        )));
    }
    if record.hold.is_some() {
        return Err(WorkError::refused(format!(
            "`{}` is on hold; release the hold before starting a firing",
            record.slug
        )));
    }
    require_prerequisites_delivered(s, record)?;
    let resolved_role = require_task_preparer(record, None, caller)?;
    let machine = s.machine()?;
    if let Some(claim) = &record.claim
        && (claim.machine != machine
            || claim
                .session
                .as_ref()
                .is_some_and(|holder| holder != caller))
    {
        return Err(WorkError::refused(format!(
            "`{}` is claimed elsewhere; only its preparing session can start its firing",
            record.slug
        )));
    }

    let unreleased_task = record
        .bindings
        .iter()
        .rev()
        .find(|b| is_open_task_binding(record, b));
    let (occurrence, role) = if let Some(binding) = unreleased_task {
        if binding.session.as_ref() != Some(caller) {
            return Err(WorkError::refused(format!(
                "outstanding occurrence belongs to `{}` rather than `{caller}`",
                binding
                    .session
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "another session".into())
            )));
        }
        let occ = binding
            .attempt
            .occurrence
            .ok_or_else(|| WorkError::refused("outstanding task assignment has no occurrence"))?;
        if requested_occurrence.is_some_and(|req| req != occ) {
            return Err(stale(
                "the requested occurrence does not match the outstanding reserved occurrence",
            ));
        }
        match binding.attempt.task_run.as_ref() {
            Some(TaskRunAuthorization::Authorized { plan, .. }) if plan == &approved => {}
            Some(TaskRunAuthorization::Authorized { .. }) => {
                return Err(WorkError::refused(
                    "the outstanding occurrence belongs to a superseded task-plan version",
                ));
            }
            Some(TaskRunAuthorization::PriorExecutor) => {
                return Err(WorkError::refused(
                    "a prior-executor task assignment is still open; reconcile it before starting a new firing",
                ));
            }
            None => {
                return Err(WorkError::refused(
                    "outstanding task assignment is missing authorization metadata",
                ));
            }
        }
        (occ, Some(binding.role.clone()))
    } else {
        // Deliberate start without an active runner reservation: only unambiguous
        // work is admitted.
        let latest_open = all_firings
            .last()
            .filter(|f| !has_outcome(record, f.occurrence));
        let occ = match requested_occurrence {
            Some(occ) => occ,
            None => match latest_open {
                Some(f) if f.actor == &Actor::Session(caller.clone()) => f.occurrence,
                Some(_) => {
                    return Err(WorkError::refused(
                        "another session already has an unresolved firing",
                    ));
                }
                None => match &record.schedule {
                    None => s.now,
                    Some(TaskSchedule::At(at)) => *at,
                    Some(TaskSchedule::Cron(_)) => {
                        return Err(WorkError::refused(
                            "recurring task has no outstanding occurrence; pass `--occurrence <RFC 3339>` or wait for runner pickup",
                        ));
                    }
                },
            },
        };
        (occ, resolved_role)
    };

    if has_outcome(record, occurrence) {
        return Err(stale("that occurrence already has its outcome"));
    }
    if let Some(latest) = all_firings.last() {
        if latest.occurrence > occurrence {
            return Err(stale("a later occurrence has started since"));
        }
        if latest.occurrence == occurrence {
            if latest.actor == &Actor::Session(caller.clone()) {
                return Ok(ValidatedTaskStart {
                    occurrence,
                    role,
                    already_recorded: true,
                });
            }
            return Err(WorkError::refused(
                "that occurrence was started by a different session",
            ));
        }
        if !has_outcome(record, latest.occurrence) {
            return Err(WorkError::refused(
                "a prior occurrence still has no recorded outcome",
            ));
        }
    }
    Ok(ValidatedTaskStart {
        occurrence,
        role,
        already_recorded: false,
    })
}

/// Verifies that `record` resolves unambiguously to `caller` (optionally on
/// `selected_runtime`) and returns the resolved role evidence if any.
pub(super) fn require_task_preparer(
    record: &TodoRecord,
    selected_runtime: Option<&RuntimeName>,
    caller: &SessionRef,
) -> Result<Option<RoleName>, WorkError> {
    match resolve_task_preparer(record, selected_runtime) {
        TaskPreparerStatus::Resolved { session, role } if &session == caller => Ok(role),
        TaskPreparerStatus::Resolved { session, .. } => Err(WorkError::refused(format!(
            "task `{}` belongs to preparing session `{session}`, not `{caller}`",
            record.slug
        ))),
        TaskPreparerStatus::StillOpen { role, attempt, .. } => Err(WorkError::refused(format!(
            "preparation attempt {role}/{attempt} is still open"
        ))),
        TaskPreparerStatus::Missing { reason } | TaskPreparerStatus::Conflicting { reason } => {
            Err(WorkError::refused(reason))
        }
        TaskPreparerStatus::WrongRuntime {
            session,
            expected_runtime,
        } => Err(WorkError::refused(format!(
            "preparer `{session}` does not match runtime `{expected_runtime}`"
        ))),
    }
}

/// Resolves the preparing session that owns `record`'s current `task-plan`
/// version from retained evidence without normalizing native IDs or inferring
/// ownership from creator, approver, parent, or most recent role.
pub(super) fn resolve_task_preparer(
    record: &TodoRecord,
    selected_runtime: Option<&RuntimeName>,
) -> TaskPreparerStatus {
    if let Some(open) = record.bindings.iter().find(|b| b.is_open_role_attempt()) {
        return TaskPreparerStatus::StillOpen {
            role: open.role.clone(),
            attempt: open.attempt.number,
            session: open.session.clone(),
        };
    }
    let Some(version) = record
        .artifact(artifact_names::TASK_PLAN)
        .and_then(|artifact| artifact.versions.last())
    else {
        return TaskPreparerStatus::Missing {
            reason: "task has no `task-plan` artifact".into(),
        };
    };
    let Actor::Session(writer) = &version.writer else {
        return TaskPreparerStatus::Missing {
            reason: "current `task-plan` version has no recorded session writer".into(),
        };
    };
    if let Some(expected) = selected_runtime
        && &writer.runtime != expected
    {
        return TaskPreparerStatus::WrongRuntime {
            session: writer.clone(),
            expected_runtime: expected.as_str().to_owned(),
        };
    }
    // Verify against any completed/retained delegated child preparation attempt
    // covering this `task-plan` version (exact SessionRef equality only).
    let covering_child = record.bindings.iter().rev().find(|b| {
        b.attempt.assignment == AssignmentKind::Child
            && b.attempt.failed_at.is_none()
            && b.attempt.no_start_reason.is_none()
            && b.attempt
                .completion_sequence
                .is_none_or(|seq| seq >= version.sequence)
    });
    if let Some(child) = covering_child {
        match &child.session {
            Some(bound) if bound == writer => {
                if child
                    .attempt
                    .runtime
                    .as_ref()
                    .is_some_and(|rt| rt != &writer.runtime)
                {
                    return TaskPreparerStatus::Conflicting {
                        reason: format!(
                            "retained preparation binding {}/{} runtime conflicts with writer `{writer}`",
                            child.role, child.attempt.number
                        ),
                    };
                }
                return TaskPreparerStatus::Resolved {
                    session: writer.clone(),
                    role: Some(child.role.clone()),
                };
            }
            Some(bound) => {
                return TaskPreparerStatus::Conflicting {
                    reason: format!(
                        "retained delegated preparation binding {}/{} names `{bound}` but current `task-plan` writer is `{writer}`",
                        child.role, child.attempt.number
                    ),
                };
            }
            None => {
                return TaskPreparerStatus::Conflicting {
                    reason: format!(
                        "retained delegated preparation binding {}/{} has no recorded session",
                        child.role, child.attempt.number
                    ),
                };
            }
        }
    }
    // Verify against a matching retained non-task binding (released driver or
    // earlier child) when present.
    if let Some(matching) = record.bindings.iter().rev().find(|b| {
        b.attempt.assignment != AssignmentKind::Task
            && b.attempt.failed_at.is_none()
            && b.attempt.no_start_reason.is_none()
            && b.session.as_ref() == Some(writer)
    }) {
        if matching
            .attempt
            .runtime
            .as_ref()
            .is_some_and(|rt| rt != &writer.runtime)
        {
            return TaskPreparerStatus::Conflicting {
                reason: format!(
                    "retained binding {}/{} runtime conflicts with writer `{writer}`",
                    matching.role, matching.attempt.number
                ),
            };
        }
        return TaskPreparerStatus::Resolved {
            session: writer.clone(),
            role: Some(matching.role.clone()),
        };
    }
    // If an unreleased driver binding exists for a different session, treat as
    // conflicting evidence rather than silently choosing one.
    if let Some(driver) = record.bindings.iter().rev().find(|b| {
        b.attempt.assignment == AssignmentKind::Driver
            && b.attempt.released_at.is_none()
            && b.attempt.failed_at.is_none()
            && b.session.as_ref().is_some_and(|s| s != writer)
    }) {
        return TaskPreparerStatus::Conflicting {
            reason: format!(
                "active driver binding {}/{} names `{}` but current `task-plan` writer is `{writer}`",
                driver.role,
                driver.attempt.number,
                driver
                    .session
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default()
            ),
        };
    }
    // Direct preparation with no separate preparation attempt binding.
    TaskPreparerStatus::Resolved {
        session: writer.clone(),
        role: None,
    }
}

/// The open (unreleased and unconsumed) `AssignmentKind::Task` binding on `record`, if any.
pub(super) fn outstanding_task_run(record: &TodoRecord) -> Option<OutstandingTaskRun> {
    let binding = record
        .bindings
        .iter()
        .rev()
        .find(|b| is_open_task_binding(record, b))?;
    let occurrence = binding.attempt.occurrence?;
    let authorization = binding.attempt.task_run.clone()?;
    Some(OutstandingTaskRun {
        occurrence,
        semantic_key: binding.attempt.semantic_key.clone(),
        session: binding.session.clone(),
        role: binding.role.clone(),
        authorization,
    })
}

/// A task's optional schedule, last firing, outstanding run, and resolved
/// preparer identity. Returned for every `TodoKind::Task` and `None` for other
/// kinds.
pub(super) fn timing(
    record: &TodoRecord,
    selected_runtime: Option<&RuntimeName>,
) -> Option<TaskTiming> {
    if record.kind != TodoKind::Task {
        return None;
    }
    let last_fired = record
        .stamps
        .iter()
        .rev()
        .find_map(|stamp| match &stamp.fact {
            StampFact::TaskFiringStarted { occurrence } => Some(Firing {
                occurrence: *occurrence,
                started: stamp.at,
                session: match &stamp.actor {
                    Actor::Session(s) => Some(s.clone()),
                    _ => None,
                },
                outcome: record.stamps.iter().rev().find_map(|s| match &s.fact {
                    StampFact::TaskOutcome {
                        occurrence: o,
                        result,
                        reason,
                    } if o == occurrence => Some(match result {
                        TaskResult::Success => TaskOutcome::Success,
                        TaskResult::Error => TaskOutcome::Error {
                            reason: reason.clone(),
                        },
                    }),
                    _ => None,
                }),
            }),
            _ => None,
        });
    Some(TaskTiming {
        todo_id: record.id.clone(),
        schedule: record.schedule.clone(),
        catch_up: record.catch_up,
        last_fired,
        outstanding: outstanding_task_run(record),
        preparer: resolve_task_preparer(record, selected_runtime),
    })
}

pub(super) fn reserve_task_run(
    work: &Work,
    project: &ProjectRef,
    todo: &TodoSlug,
    request: &TaskRunReservationRequest,
) -> Result<ReservedTaskRun, WorkInterfaceError> {
    let mut s = Session::open(work, project)?;
    let index = s.enter(todo)?;
    s.refuse_withdrawing(index)?;
    let machine = s.machine()?;
    let selected_runtime =
        RuntimeName::parse(s.config.runner_runtime().map_err(WorkError::from)?.name())
            .map_err(|e| WorkError::refused(e.to_string()))?;
    let record = &s.items[index].record;
    if record.kind != TodoKind::Task {
        return Err(WorkError::refused(format!("`{todo}` is not a task")).into());
    }
    if record.status != TodoStatus::Active || record.hold.is_some() {
        return Err(WorkError::refused(format!(
            "`{todo}` is not active and unheld; cannot reserve task occurrence"
        ))
        .into());
    }
    require_prerequisites_delivered(&s, record)?;
    let approved = require_task_approval(record)?;
    if approved != request.plan {
        return Err(WorkError::refused(format!(
            "`{todo}` authorized `task-plan` changed before reservation"
        ))
        .into());
    }
    require_task_preparer(record, Some(&selected_runtime), &request.writer)?;
    if let Some(claim) = &record.claim
        && (claim.machine != machine || claim.session.is_some())
    {
        return Err(WorkError::refused(format!(
            "`{todo}` is claimed elsewhere; cannot reserve task occurrence"
        ))
        .into());
    }
    if let Some(existing) = record
        .bindings
        .iter()
        .rev()
        .find(|b| is_open_task_binding(record, b))
    {
        if existing.attempt.occurrence == Some(request.occurrence)
            && existing.session.as_ref() == Some(&request.writer)
            && let Some(TaskRunAuthorization::Authorized { plan, timing_basis }) =
                existing.attempt.task_run.as_ref()
            && plan == &request.plan
        {
            return Ok(ReservedTaskRun {
                todo_id: record.id.clone(),
                key: existing.attempt.semantic_key.clone(),
                occurrence: request.occurrence,
                writer: request.writer.clone(),
                role: existing.role.clone(),
                plan: plan.clone(),
                timing_basis: *timing_basis,
            });
        }
        return Err(WorkError::refused(format!(
            "unresolved task assignment `{}` must be reconciled first",
            existing.attempt.semantic_key
        ))
        .into());
    }
    if firings(record)
        .last()
        .is_some_and(|f| !has_outcome(record, f.occurrence))
    {
        return Err(WorkError::refused(format!(
            "`{todo}` has an unresolved firing; cannot reserve a new occurrence"
        ))
        .into());
    }
    let todo_id = record.id.clone();
    let key = instrukt_runner::keyed::task_key(
        project.slug.as_str(),
        todo_id.as_str(),
        request.occurrence,
    );
    if record
        .bindings
        .iter()
        .any(|b| b.attempt.semantic_key == key && b.attempt.no_start_reason.is_none())
    {
        return Err(WorkError::refused(format!(
            "occurrence `{}` was already reserved for `{todo}`",
            request.occurrence
        ))
        .into());
    }
    let number = record
        .bindings
        .iter()
        .filter(|b| b.role == request.role)
        .map(|b| b.attempt.number)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| WorkError::refused("role attempt counter is exhausted"))?;
    let binding = Binding {
        role: request.role.clone(),
        session: Some(request.writer.clone()),
        worktree: None,
        attempt: Attempt {
            number,
            semantic_key: key.clone(),
            occurrence: Some(request.occurrence),
            runtime: Some(selected_runtime),
            lane: Some(instrukt_runner::interfaces::Lane::TaskRun),
            assignment: AssignmentKind::Task,
            task_run: Some(TaskRunAuthorization::Authorized {
                plan: request.plan.clone(),
                timing_basis: request.timing_basis,
            }),
            ..Default::default()
        },
    };
    let now = s.now;
    s.commit("task occurrence reserved", |s| {
        let record = &mut s.items[index].record;
        if record.claim.is_none() {
            record.claim = Some(Claim {
                machine: machine.clone(),
                session: None,
                at: now,
            });
        }
        record.bindings.push(binding);
        Ok(())
    })?;
    admitted(&s, index, &machine, |b| {
        b.attempt.semantic_key == key
            && b.attempt.assignment == AssignmentKind::Task
            && b.attempt.released_at.is_none()
            && b.session.as_ref() == Some(&request.writer)
    })
    .map_err(|why| {
        WorkError::refused(format!(
            "the task occurrence reservation {why}; no runtime wake was attempted"
        ))
    })?;
    Ok(ReservedTaskRun {
        todo_id,
        key,
        occurrence: request.occurrence,
        writer: request.writer.clone(),
        role: request.role.clone(),
        plan: request.plan.clone(),
        timing_basis: request.timing_basis,
    })
}

pub(super) fn cancel_unsent_task_run(
    work: &Work,
    project: &ProjectRef,
    todo: &TodoSlug,
    key: &str,
    reason: &str,
) -> Result<bool, WorkInterfaceError> {
    let mut s = Session::open(work, project)?;
    let index = s.enter(todo)?;
    let machine = s.machine()?;
    let record = &s.items[index].record;
    let Some(binding) = record
        .bindings
        .iter()
        .find(|b| b.attempt.semantic_key == key && is_open_task_binding(record, b))
    else {
        return Ok(false);
    };
    let Some(occurrence) = binding.attempt.occurrence else {
        return Ok(false);
    };
    // Never retire a reservation that already recorded a start or moved its
    // claim to a session.
    if firings(record).iter().any(|f| f.occurrence == occurrence) {
        return Ok(false);
    }
    if record
        .claim
        .as_ref()
        .is_some_and(|c| c.machine != machine || c.session.is_some())
    {
        return Ok(false);
    }
    let now = s.now;
    let reason_text = reason.to_owned();
    s.commit("unsent task occurrence retired", |s| {
        let record = &mut s.items[index].record;
        if let Some(binding_idx) = record
            .bindings
            .iter()
            .position(|b| b.attempt.semantic_key == key && is_open_task_binding(record, b))
        {
            let binding = &mut record.bindings[binding_idx];
            // Detach session/runtime from the retired unsent reservation so
            // SQLite's UNIQUE(runtime, semantic_key) does not block a later
            // newly approved plan for the same occurrence while keeping
            // this released binding's audit evidence intact.
            binding.session = None;
            binding.attempt.runtime = None;
            binding.attempt.released_at = Some(now);
            binding.attempt.no_start_reason = Some(reason_text);
        }
        if record
            .claim
            .as_ref()
            .is_some_and(|c| c.machine == machine && c.session.is_none())
        {
            record.claim = None;
        }
        Ok(())
    })?;
    Ok(true)
}

pub(super) fn record_firing_started(
    work: &Work,
    project: &ProjectRef,
    todo: &TodoSlug,
    occurrence: Timestamp,
    session: &SessionRef,
) -> Result<(), WorkInterfaceError> {
    let mut s = Session::open(work, project)?;
    let index = s.enter(todo)?;
    let machine = s.machine()?;
    let validated = validate_task_run_start(&s, index, session, Some(occurrence))?;
    let now = s.now;
    let actor = Actor::Session(session.clone());
    let fingerprint = instrukt_core::publication::EvalFingerprint::current(work.home())
        .map_err(WorkError::from)?
        .map(|f| f.fingerprint);
    let (model, model_provenance) = s.model_of(&actor);
    s.commit("task firing started", |s| {
        let record = &mut s.items[index].record;
        assign_task_start_claim(record, &machine, session, now);
        if !validated.already_recorded {
            let sequence = record.next_sequence();
            record.stamps.push(StampRecord {
                source_comment_key: None,
                fact: StampFact::TaskFiringStarted {
                    occurrence: validated.occurrence,
                },
                at: now,
                actor,
                model,
                eval_fingerprint: fingerprint,
                role: validated.role,
                human_involved: None,
                sequence,
                model_provenance,
            });
        }
        Ok(())
    })?;
    Ok(())
}

pub(super) fn task_occurrence_standing(
    work: &Work,
    project: &ProjectRef,
    todo: &TodoSlug,
    occurrence: Timestamp,
) -> Result<TaskOccurrenceStanding, WorkInterfaceError> {
    let s = Session::open_read(work, project)?;
    let Some(index) = s.find(todo, true) else {
        return Ok(TaskOccurrenceStanding::Missing);
    };
    let record = &s.items[index].record;
    if has_outcome(record, occurrence) {
        return Ok(TaskOccurrenceStanding::OutcomeRecorded);
    }
    if record.status != TodoStatus::Active {
        return Ok(TaskOccurrenceStanding::Inactive {
            status: record.status,
        });
    }
    if record
        .claim
        .as_ref()
        .is_some_and(|claim| claim.session.is_some())
    {
        return Ok(TaskOccurrenceStanding::ClaimedBySession);
    }
    Ok(TaskOccurrenceStanding::Active)
}

pub(super) fn active_task_bindings(
    work: &Work,
    project: &ProjectRef,
) -> Result<Vec<ActiveTaskBinding>, WorkInterfaceError> {
    let s = Session::open_read(work, project)?;
    let mut out = Vec::new();
    for item in &s.items {
        let record = &item.record;
        if record.status != TodoStatus::Active {
            continue;
        }
        let Some(claim_session) = record.claim.as_ref().and_then(|c| c.session.as_ref()) else {
            continue;
        };
        if let Some(binding) =
            record.bindings.iter().rev().find(|b| {
                is_open_task_binding(record, b) && b.session.as_ref() == Some(claim_session)
            })
        {
            out.push(ActiveTaskBinding {
                todo: record.slug.clone(),
                role: binding.role.clone(),
                session: claim_session.clone(),
            });
        }
    }
    Ok(out)
}

pub(super) fn active_session_binding(
    work: &Work,
    project: &ProjectRef,
    todo: &TodoSlug,
    session: &SessionRef,
) -> Result<Option<ActiveSessionBinding>, WorkInterfaceError> {
    let s = Session::open_read(work, project)?;
    let Some(index) = s.find(todo, true) else {
        return Ok(None);
    };
    let record = &s.items[index].record;
    Ok(record
        .bindings
        .iter()
        .rev()
        .find(|b| {
            b.session.as_ref() == Some(session)
                && b.attempt.released_at.is_none()
                && !is_completed_prior_executor_attempt(&b.attempt, &record.stamps)
        })
        .map(|b| ActiveSessionBinding {
            semantic_key: b.attempt.semantic_key.clone(),
            assignment: b.attempt.assignment,
        }))
}

#[cfg(test)]
mod tests {
    use super::{resolve_task_preparer, timing};
    use crate::evidence::{Actor, ArtifactName, TodoStatus, artifact_names};
    use crate::work::_model::{Artifact, Attempt, Binding, TodoId, TodoRecord, Version, digest_of};
    use instrukt_core::ids::{ProjectSlug, RoleName, RuntimeName, SessionRef, TodoSlug};
    use instrukt_runner::interfaces::{AssignmentKind, CatchUp, TaskPreparerStatus, TodoKind};

    fn ts() -> jiff::Timestamp {
        "2030-01-06T08:00:00Z".parse().unwrap()
    }

    fn task_record(writer: Actor, bindings: Vec<Binding>) -> TodoRecord {
        let at = ts();
        TodoRecord {
            schema: 1,
            id: TodoId::parse("0123456789abcdef0123456789abcdef").unwrap(),
            project: ProjectSlug::parse("demo").unwrap(),
            slug: TodoSlug::parse("daily").unwrap(),
            prior_slugs: Vec::new(),
            kind: TodoKind::Task,
            status: TodoStatus::Active,
            created: at,
            created_by: Actor::Person { name: "dev".into() },
            human_involved: None,
            revision: 1,
            group: None,
            after: Vec::new(),
            schedule: None,
            catch_up: CatchUp::Once,
            claim: None,
            branch: None,
            bindings,
            hold: None,
            hold_history: Vec::new(),
            label_actions: Vec::new(),
            artifacts: vec![Artifact {
                name: ArtifactName::new(artifact_names::TASK_PLAN),
                address: None,
                versions: vec![Version {
                    digest: digest_of("plan"),
                    writer,
                    created: at,
                    content: Some("do it".into()),
                    derived_from: Vec::new(),
                    grounding: Default::default(),
                    remote: None,
                    sequence: 2,
                }],
            }],
            stamps: Vec::new(),
            delivery: None,
            removal: None,
            sequence: 2,
        }
    }

    fn released_child_binding(session: SessionRef) -> Binding {
        Binding {
            role: RoleName::parse("task-preparer").unwrap(),
            session: Some(session),
            worktree: None,
            attempt: Attempt {
                runtime: Some(RuntimeName::parse("t3").unwrap()),
                assignment: AssignmentKind::Child,
                number: 1,
                semantic_key: "instrukt:todo:demo/id:task-preparer:1".into(),
                completion_sequence: Some(3),
                released_at: Some(ts()),
                ..Default::default()
            },
        }
    }

    #[test]
    fn direct_session_writer_resolves_without_binding_and_unscheduled_timing() {
        let t3 = RuntimeName::parse("t3").unwrap();
        let prep_sess = SessionRef::parse("t3:prep-1").unwrap();
        let direct = task_record(Actor::Session(prep_sess.clone()), Vec::new());
        let resolved = timing(&direct, Some(&t3)).expect("unscheduled task must return TaskTiming");
        assert!(resolved.schedule.is_none());
        assert_eq!(
            resolved.preparer,
            TaskPreparerStatus::Resolved {
                session: prep_sess,
                role: None,
            }
        );
    }

    #[test]
    fn delegated_released_child_writer_resolves_with_role() {
        let t3 = RuntimeName::parse("t3").unwrap();
        let prep_sess = SessionRef::parse("t3:prep-1").unwrap();
        let delegated = task_record(
            Actor::Session(prep_sess.clone()),
            vec![released_child_binding(prep_sess.clone())],
        );
        assert_eq!(
            resolve_task_preparer(&delegated, Some(&t3)),
            TaskPreparerStatus::Resolved {
                session: prep_sess,
                role: Some(RoleName::parse("task-preparer").unwrap()),
            }
        );
    }

    #[test]
    fn prefix_divergent_binding_and_writer_conflicts() {
        let t3 = RuntimeName::parse("t3").unwrap();
        let prep_sess = SessionRef::parse("t3:prep-1").unwrap();
        let prefixed_sess = SessionRef::parse("t3:thread:prep-1").unwrap();
        let conflicted = task_record(
            Actor::Session(prep_sess),
            vec![released_child_binding(prefixed_sess)],
        );
        assert!(matches!(
            resolve_task_preparer(&conflicted, Some(&t3)),
            TaskPreparerStatus::Conflicting { .. }
        ));
    }

    #[test]
    fn open_child_attempt_reports_still_open() {
        let t3 = RuntimeName::parse("t3").unwrap();
        let prep_sess = SessionRef::parse("t3:prep-1").unwrap();
        let mut open_binding = released_child_binding(prep_sess.clone());
        open_binding.attempt.released_at = None;
        open_binding.attempt.completion_sequence = None;
        let open = task_record(Actor::Session(prep_sess), vec![open_binding]);
        assert!(matches!(
            resolve_task_preparer(&open, Some(&t3)),
            TaskPreparerStatus::StillOpen { .. }
        ));
    }

    #[test]
    fn writer_on_other_runtime_reports_wrong_runtime() {
        let t3 = RuntimeName::parse("t3").unwrap();
        let other_rt = SessionRef::parse("codex:prep-1").unwrap();
        let wrong_rt = task_record(Actor::Session(other_rt), Vec::new());
        assert!(matches!(
            resolve_task_preparer(&wrong_rt, Some(&t3)),
            TaskPreparerStatus::WrongRuntime { .. }
        ));
    }

    #[test]
    fn non_session_writer_reports_missing() {
        let t3 = RuntimeName::parse("t3").unwrap();
        let non_session = task_record(Actor::Person { name: "dev".into() }, Vec::new());
        assert!(matches!(
            resolve_task_preparer(&non_session, Some(&t3)),
            TaskPreparerStatus::Missing { .. }
        ));
    }

    fn prior_executor_binding(occ: jiff::Timestamp, number: u64) -> Binding {
        Binding {
            role: RoleName::parse("task-runner").unwrap(),
            session: Some(SessionRef::parse("t3:legacy-task-1").unwrap()),
            worktree: None,
            attempt: Attempt {
                runtime: Some(RuntimeName::parse("t3").unwrap()),
                assignment: AssignmentKind::Task,
                occurrence: Some(occ),
                number,
                semantic_key: format!(
                    "instrukt:task:demo/0123456789abcdef0123456789abcdef:{}",
                    occ.to_string().replace(':', "%3A")
                ),
                lane: Some(instrukt_runner::interfaces::Lane::TaskRun),
                task_run: Some(instrukt_runner::interfaces::TaskRunAuthorization::PriorExecutor),
                released_at: None,
                ..Default::default()
            },
        }
    }

    fn outcome_stamp(
        occ: jiff::Timestamp,
        result: crate::evidence::TaskResult,
        sequence: u64,
    ) -> crate::evidence::StampRecord {
        crate::evidence::StampRecord {
            source_comment_key: None,
            fact: crate::evidence::StampFact::TaskOutcome {
                occurrence: occ,
                result,
                reason: (result == crate::evidence::TaskResult::Error).then(|| "failed".into()),
            },
            at: ts(),
            actor: Actor::Session(SessionRef::parse("t3:legacy-task-1").unwrap()),
            model: None,
            eval_fingerprint: None,
            role: Some(RoleName::parse("task-runner").unwrap()),
            human_involved: None,
            sequence,
            model_provenance: crate::evidence::ModelProvenance::Reported,
        }
    }

    #[test]
    fn completed_prior_executor_binding_is_not_outstanding() {
        let t3 = RuntimeName::parse("t3").unwrap();
        let prep_sess = SessionRef::parse("t3:prep-1").unwrap();
        let occ1: jiff::Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let occ2: jiff::Timestamp = "2030-01-06T09:15:00Z".parse().unwrap();
        let mut record = task_record(
            Actor::Session(prep_sess),
            vec![
                prior_executor_binding(occ1, 1),
                prior_executor_binding(occ2, 2),
            ],
        );
        record
            .stamps
            .push(outcome_stamp(occ1, crate::evidence::TaskResult::Success, 3));
        record
            .stamps
            .push(outcome_stamp(occ2, crate::evidence::TaskResult::Error, 4));

        assert!(super::outstanding_task_run(&record).is_none());
        assert!(timing(&record, Some(&t3)).unwrap().outstanding.is_none());
    }

    #[test]
    fn unresolved_prior_executor_binding_remains_outstanding() {
        let t3 = RuntimeName::parse("t3").unwrap();
        let prep_sess = SessionRef::parse("t3:prep-1").unwrap();
        let occ1: jiff::Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let occ2: jiff::Timestamp = "2030-01-06T09:15:00Z".parse().unwrap();
        let mut record = task_record(
            Actor::Session(prep_sess),
            vec![
                prior_executor_binding(occ1, 1),
                prior_executor_binding(occ2, 2),
            ],
        );
        // Only occ1 has an outcome; occ2 has started without a terminal outcome.
        record
            .stamps
            .push(outcome_stamp(occ1, crate::evidence::TaskResult::Success, 3));
        record.stamps.push(crate::evidence::StampRecord {
            source_comment_key: None,
            fact: crate::evidence::StampFact::TaskFiringStarted { occurrence: occ2 },
            at: ts(),
            actor: Actor::Session(SessionRef::parse("t3:legacy-task-1").unwrap()),
            model: None,
            eval_fingerprint: None,
            role: Some(RoleName::parse("task-runner").unwrap()),
            human_involved: None,
            sequence: 4,
            model_provenance: crate::evidence::ModelProvenance::Reported,
        });

        let outstanding = super::outstanding_task_run(&record)
            .expect("unresolved prior-executor binding must remain outstanding");
        assert_eq!(outstanding.occurrence, occ2);
        assert_eq!(
            outstanding.authorization,
            instrukt_runner::interfaces::TaskRunAuthorization::PriorExecutor
        );
        assert_eq!(
            timing(&record, Some(&t3)).unwrap().outstanding,
            Some(outstanding)
        );
    }
}
