//! Record native shared assignments and release them with their completion evidence.
use std::path::{Path, PathBuf};

use instrukt_core::{
    git,
    ids::{CommitSha, RoleName, SessionRef, TodoSlug},
    machine::MachineId,
};
use instrukt_runner::{
    interfaces::{AssignmentKind, ProjectRef, TodoKind},
    keyed,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::_session::Session;
use super::{Attempt, Binding, Outcome, TodoRecord, Work, WorkError};
use crate::evidence::TodoStatus;

fn head(root: &Path, revision: &str) -> Result<CommitSha, WorkError> {
    CommitSha::parse(
        git::run(
            root,
            ["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
        )?
        .trim(),
    )
    .map_err(|e| WorkError::refused(e.to_string()))
}
/// Fetch before a todo workspace is placed. A retained remote work branch
/// continues that branch; otherwise freshly fetched canonical main supplies
/// its base.
pub(super) fn phase_base(root: &Path, branch: &str) -> Result<(String, CommitSha), WorkError> {
    git::run(root, ["fetch", "--prune", "origin"])?;
    let main = instrukt_core::github::default_branch(root)?;
    let origin_main = format!("origin/{main}");
    let remote = format!("origin/{branch}");
    let from = if git::succeeds(
        root,
        [
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{remote}"),
        ],
    )? {
        remote
    } else {
        origin_main
    };
    let base = head(root, &from)?;
    Ok((from, base))
}
pub(super) fn clean(root: &Path) -> Result<(), WorkError> {
    if !git::run(root, ["status", "--porcelain=v1"])?.is_empty() {
        return Err(WorkError::refused(
            "shared workspace has uncommitted changes; recover the outstanding attempt in place",
        ));
    }
    for name in [
        "MERGE_HEAD",
        "rebase-merge",
        "rebase-apply",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
    ] {
        let metadata = root.join(git::run(root, ["rev-parse", "--git-path", name])?);
        if metadata.try_exists().map_err(|source| WorkError::Io {
            path: metadata.clone(),
            source,
        })? {
            return Err(WorkError::refused(
                "shared workspace has an unfinished Git operation",
            ));
        }
    }
    Ok(())
}
fn canonical(root: &Path) -> Result<PathBuf, WorkError> {
    root.canonicalize().map_err(|source| WorkError::Io {
        path: root.into(),
        source,
    })
}
fn orchestrator(s: &Session<'_>, index: usize) -> Result<(), WorkError> {
    let caller = s.caller_session()?.ok_or_else(|| {
        WorkError::refused("this operation requires the claim-holding orchestrator session")
    })?;
    let machine = s.machine()?;
    let record = &s.items[index].record;
    if !record
        .claim
        .as_ref()
        .is_some_and(|c| c.machine == machine && c.session.as_ref() == Some(&caller))
    {
        return Err(WorkError::refused(
            "claimed elsewhere; only the claim-holding orchestrator may reserve or bind a role",
        ));
    }
    if record.status != TodoStatus::Active || record.hold.is_some() {
        return Err(WorkError::refused(
            "native assignment requires active, unheld work",
        ));
    }
    Ok(())
}
/// Whether `assignment`, just reserved on item `index`, may be
/// returned with `dispatch_allowed`: the row the state database holds now,
/// never the session's copy, must still stand on the calling
/// orchestrator's claim, active and unheld, with the reservation unbound,
/// and in the same snapshot no withdrawal of the todo may be open. A change
/// another command made meanwhile, or a withdrawal opened meanwhile,
/// refuses; the reservation stays recorded, with nothing started by this
/// call.
fn dispatch_admitted(
    s: &Session<'_>,
    index: usize,
    assignment: &NativeAssignment,
) -> Result<(), WorkError> {
    let slug = s.items[index].record.slug.clone();
    let not_admitted = |why: &str| {
        WorkError::refused(format!(
            "attempt {} of `{}` on `{slug}` is recorded, but {why}; it is not admitted for dispatch, so start nothing for it. See where the todo and this attempt stand with `instrukt todo show {slug}` before acting on it",
            assignment.attempt, assignment.role
        ))
    };
    let Some((live, withdrawing)) = s.confirmed(index)? else {
        return Err(not_admitted("the todo is gone from this computer's record"));
    };
    if withdrawing {
        return Err(not_admitted(
            "the todo's withdrawal is releasing its working resources",
        ));
    }
    let record = &live.record;
    let caller = s.caller_session()?;
    let machine = s.machine()?;
    let claimed = record
        .claim
        .as_ref()
        .is_some_and(|c| c.machine == machine && caller.is_some() && c.session == caller);
    if !claimed {
        return Err(not_admitted("the todo is claimed elsewhere now"));
    }
    if record.status != TodoStatus::Active || record.hold.is_some() {
        return Err(not_admitted("the todo is no longer active and unheld"));
    }
    let reserved = record.bindings.iter().any(|b| {
        b.attempt.semantic_key == assignment.semantic_key
            && b.attempt.released_at.is_none()
            && b.session.is_none()
    });
    if !reserved {
        return Err(not_admitted(
            "the todo's record no longer holds the reservation",
        ));
    }
    Ok(())
}

/// Invariant 3: enforce human PRD approval before implementation or
/// finalization for features and any todo carrying a `prd` artifact.
pub(super) fn require_prd_approval(record: &TodoRecord) -> Result<(), WorkError> {
    let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
    if !crate::workflow::prd_approval_satisfied(&evidence) {
        return Err(WorkError::refused(format!(
            "PRD approval is required before implementation or finalization; record it with `instrukt todo stamp {} --prd-approved --by human`",
            record.slug
        )));
    }
    Ok(())
}

/// Invariant 3: enforce human irreversibility sign-off before build or
/// finalization when `workflow.irreversible_sign_off` is on and the todo is
/// classified as irreversible.
pub(super) fn require_irreversibility_sign_off(
    record: &TodoRecord,
    setting_on: bool,
) -> Result<(), WorkError> {
    let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
    if crate::workflow::irreversibility_sign_off_owed(&evidence, setting_on) {
        return Err(WorkError::refused(format!(
            "irreversibility sign-off is required before build or finalization; record it with `instrukt todo stamp {} --irreversible-sign-off --by human` or by a project owner removing `needs-sign-off` on GitHub",
            record.slug
        )));
    }
    Ok(())
}
/// Invariant 3: enforce human task-plan approval before executing a task firing.
pub(super) fn require_task_approval(record: &TodoRecord) -> Result<(), WorkError> {
    let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
    if !crate::workflow::task_approval_satisfied(&evidence) {
        return Err(WorkError::refused(format!(
            "task approval is required before starting a task firing; record it with `instrukt todo stamp {} --task-approved --by human`",
            record.slug
        )));
    }
    Ok(())
}

/// Checks inside an open work `Session` that every expanded prerequisite of
/// `record` has reached `TodoStatus::Delivered`, taking no second writer lock.
pub(super) fn require_prerequisites_delivered(
    s: &Session<'_>,
    record: &TodoRecord,
) -> Result<(), WorkError> {
    let prereqs = super::_ports::expand(s, record);
    for prereq in prereqs {
        match prereq {
            crate::evidence::Prerequisite::EmptyHolder(slug) => {
                return Err(WorkError::refused(format!(
                    "prerequisite group `{slug}` has no child todos delivered yet"
                )));
            }
            crate::evidence::Prerequisite::Todo(slug) => {
                let delivered = s
                    .find(&slug, true)
                    .is_some_and(|i| s.items[i].record.status == TodoStatus::Delivered);
                if !delivered {
                    return Err(WorkError::refused(format!(
                        "prerequisite `{slug}` is not delivered yet"
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Validated decision of the single shared task-firing-start owner check
/// (`record_dispatch`, `record_firing_started`, and CLI `--task-firing-started`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ValidatedTaskStart {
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
    expected_key: Option<&str>,
) -> Result<ValidatedTaskStart, WorkError> {
    use instrukt_runner::interfaces::{AssignmentKind, TaskSchedule};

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
    if let Some(occ) = requested_occurrence {
        if record.stamps.iter().any(|st| {
            matches!(
                &st.fact,
                crate::evidence::StampFact::TaskOutcome { occurrence, .. } if *occurrence == occ
            )
        }) {
            return Err(stale("that occurrence already has its outcome"));
        }
        if record.stamps.iter().any(|st| {
            matches!(
                &st.fact,
                crate::evidence::StampFact::TaskFiringStarted { occurrence } if *occurrence > occ
            )
        }) {
            return Err(stale("a later occurrence has started since"));
        }
    }
    require_task_approval(record)?;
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
    let approved = crate::workflow::authorized_task_plan(&super::_ports::to_evidence(
        record.clone(),
        Vec::new(),
    ))
    .ok_or_else(|| {
        WorkError::refused(format!(
            "task approval is required before starting a task firing; record it with `instrukt todo stamp {} --task-approved --by human`",
            record.slug
        ))
    })?;
    let resolved_role = super::_ports::require_task_preparer(record, None, caller)?;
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

    let unreleased_task =
        record.bindings.iter().rev().find(|b| {
            b.attempt.assignment == AssignmentKind::Task && b.attempt.released_at.is_none()
        });
    let (occurrence, role) = if let Some(key) = expected_key {
        let binding = record
            .bindings
            .iter()
            .rev()
            .find(|b| b.attempt.semantic_key == key)
            .ok_or_else(|| WorkError::refused("the runtime result has no reserved assignment"))?;
        if binding.attempt.released_at.is_some() {
            return Err(stale("the reserved occurrence was already closed"));
        }
        if binding.attempt.assignment != AssignmentKind::Task
            || binding.session.as_ref() != Some(caller)
        {
            return Err(WorkError::refused(
                "the reserved assignment was bound to a different session",
            ));
        }
        let occ = binding
            .attempt
            .occurrence
            .ok_or_else(|| WorkError::refused("the reserved task assignment has no occurrence"))?;
        if requested_occurrence.is_some_and(|req| req != occ) {
            return Err(WorkError::refused(
                "the runtime receipt occurrence does not match the reserved occurrence",
            ));
        }
        if let (Some(d), Some(seq)) = (
            binding.attempt.authorized_plan_digest.as_deref(),
            binding.attempt.authorized_plan_sequence,
        ) && (d != approved.digest || seq != approved.sequence)
        {
            return Err(WorkError::refused(
                "the reserved occurrence belongs to a superseded task-plan version",
            ));
        }
        if record.claim.is_none() {
            return Err(WorkError::refused(
                "the execution claim was released during dispatch",
            ));
        }
        (occ, Some(binding.role.clone()))
    } else if let Some(binding) = unreleased_task {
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
        if let (Some(d), Some(seq)) = (
            binding.attempt.authorized_plan_digest.as_deref(),
            binding.attempt.authorized_plan_sequence,
        ) && (d != approved.digest || seq != approved.sequence)
        {
            return Err(WorkError::refused(
                "the outstanding occurrence belongs to a superseded task-plan version",
            ));
        }
        (occ, Some(binding.role.clone()))
    } else {
        // Deliberate start without an active runner reservation: only unambiguous
        // work is admitted.
        let latest_open = record
            .stamps
            .iter()
            .rev()
            .find_map(|st| match &st.fact {
                crate::evidence::StampFact::TaskFiringStarted { occurrence } => {
                    Some((*occurrence, &st.actor))
                }
                _ => None,
            })
            .filter(|(occ, _)| {
                !record.stamps.iter().any(|st| {
                    matches!(
                        &st.fact,
                        crate::evidence::StampFact::TaskOutcome { occurrence: o, .. } if o == occ
                    )
                })
            });
        let occ = match requested_occurrence {
            Some(occ) => occ,
            None => match latest_open {
                Some((occ, actor)) if actor == &crate::evidence::Actor::Session(caller.clone()) => {
                    occ
                }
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

    let mut latest_firing: Option<(Timestamp, &crate::evidence::Actor)> = None;
    for st in &record.stamps {
        if let crate::evidence::StampFact::TaskFiringStarted {
            occurrence: started,
        } = &st.fact
        {
            latest_firing = Some((*started, &st.actor));
        }
    }
    let has_outcome = |occ: Timestamp| {
        record.stamps.iter().any(|st| {
            matches!(
                &st.fact,
                crate::evidence::StampFact::TaskOutcome { occurrence: o, .. } if *o == occ
            )
        })
    };
    if has_outcome(occurrence) {
        return Err(stale("that occurrence already has its outcome"));
    }
    if let Some((latest_occ, latest_actor)) = latest_firing {
        if latest_occ > occurrence {
            return Err(stale("a later occurrence has started since"));
        }
        if latest_occ == occurrence {
            if latest_actor == &crate::evidence::Actor::Session(caller.clone()) {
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
        if !has_outcome(latest_occ) {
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
fn native_selection(
    s: &Session<'_>,
    role: &RoleName,
    procedure: Option<&str>,
) -> Result<Option<instrukt_core::config::AgentSelection>, WorkError> {
    let dispatch = procedure
        .map(|id| id.parse::<instrukt_core::ids::SnippetId>())
        .transpose()
        .map_err(|e| WorkError::refused(e.to_string()))?
        .as_ref()
        .map(|id| instrukt_runner::launch::procedure(s.home(), id))
        .transpose()
        .map_err(|e| WorkError::refused(e.to_string()))?;
    let role = dispatch
        .as_ref()
        .and_then(|p| p.role.as_deref())
        .unwrap_or(role.as_str());
    let candidates = s.config.agents()?.select(Some(role), None)?;
    let runtime = s.config.runner_runtime()?;
    let adapter = s
        .work
        .runtimes()
        .adapter(runtime.name, s.work.env())
        .map_err(|e| WorkError::refused(e.to_string()))?;
    let selected = instrukt_runner::agents::select(
        s.home(),
        &candidates,
        adapter.last_snapshot().as_ref().map(|s| &s.snapshot),
        s.now,
    )
    .map_err(|e| WorkError::refused(e.to_string()))?;
    Ok(Some(adapter.native_selection(&selected)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAssignment {
    pub dispatcher: Option<SessionRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<instrukt_core::config::AgentSelection>,
    pub runtime: instrukt_core::ids::RuntimeName,
    pub dispatch_allowed: bool,
    pub brief: String,
    pub procedure: Option<String>,
    pub args: Option<String>,
    pub role: RoleName,
    pub attempt: u64,
    pub semantic_key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<CommitSha>,
}

/// The native session of the role's most recent earlier attempt that has a
/// bound session on the reservation's runtime, with the selection and the
/// dispatching session that attempt retained where it holds them. That attempt can be older than the role's
/// latest attempt when later attempts never bound or bound on another runtime.
/// Whether the session is still usable is native evidence, not part of this
/// fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PriorSession {
    pub session: SessionRef,
    pub attempt: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<instrukt_core::config::AgentSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dispatcher: Option<SessionRef>,
}

/// A reserved role attempt as its reservation replies: the retained native
/// inputs and, derived from the record's bindings when the reply is made, the
/// role's prior session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReservedAttempt {
    #[serde(flatten)]
    pub assignment: NativeAssignment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prior_session: Option<PriorSession>,
}

/// The highest-numbered worker attempt of `role` below `attempt` whose binding
/// carries a session of `runtime`. A worker binding the state migration carried
/// forward records its kind as unspecified and retains no assignment.
fn prior_session(
    bindings: &[Binding],
    role: &RoleName,
    attempt: u64,
    runtime: &instrukt_core::ids::RuntimeName,
) -> Option<PriorSession> {
    bindings
        .iter()
        .filter(|b| {
            &b.role == role
                && b.attempt.number < attempt
                && matches!(
                    b.attempt.assignment,
                    AssignmentKind::Child | AssignmentKind::Workspace | AssignmentKind::Unspecified
                )
        })
        .filter_map(|b| {
            let session = b.session.as_ref().filter(|s| &s.runtime == runtime)?;
            Some((b, session))
        })
        .max_by_key(|(b, _)| b.attempt.number)
        .map(|(b, session)| {
            let assignment = b.attempt.native_assignment.as_ref();
            PriorSession {
                session: session.clone(),
                attempt: b.attempt.number,
                selection: assignment.and_then(|a| a.selection.clone()),
                dispatcher: assignment.and_then(|a| a.dispatcher.clone()),
            }
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoppedChild {
    pub session: SessionRef,
    pub stopped: bool,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<CommitSha>,
}

pub struct AttemptRequest<'a> {
    pub todo: &'a TodoSlug,
    pub role: &'a RoleName,
    pub procedure: Option<&'a str>,
    pub args: Option<&'a str>,
    pub brief: &'a str,
}
pub struct NativeBinding<'a> {
    pub todo: &'a TodoSlug,
    pub role: &'a RoleName,
    pub attempt: u64,
    pub session: &'a SessionRef,
    pub worktree: Option<&'a Path>,
    pub branch: Option<&'a str>,
    pub base: Option<&'a CommitSha>,
}
pub struct AttemptResolution<'a> {
    pub todo: &'a TodoSlug,
    pub role: &'a RoleName,
    pub attempt: u64,
    pub reason: &'a str,
    pub evidence: Option<&'a StoppedChild>,
}
/// Supplied native recorded-workspace evidence for deliberate orchestrator entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriverPlacement {
    pub title: String,
    pub session: SessionRef,
    pub key: String,
    pub worktree: PathBuf,
    pub branch: String,
    pub head: CommitSha,
    pub source: String,
}
pub struct WorkspaceRequest<'a> {
    pub todo: &'a TodoSlug,
    pub role: &'a RoleName,
    pub cwd: &'a Path,
    pub evidence: Option<&'a DriverPlacement>,
}

impl Work {
    /// Reserve immutable native dispatch inputs without runtime I/O.
    pub fn prepare_attempt(
        &self,
        project: &ProjectRef,
        request: &AttemptRequest<'_>,
    ) -> Result<ReservedAttempt, WorkError> {
        let AttemptRequest {
            todo,
            role,
            procedure,
            args,
            brief,
        } = *request;
        if brief.trim().is_empty() {
            return Err(WorkError::refused("an assignment needs a nonempty brief"));
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        orchestrator(&s, index)?;
        let runtime = instrukt_core::ids::RuntimeName::parse(s.config.runner_runtime()?.name())
            .map_err(|e| WorkError::refused(e.to_string()))?;
        let record = &s.items[index].record;
        if let Some(active) = record.bindings.iter().find(|b| b.is_open_role_attempt()) {
            let assignment = active.attempt.native_assignment.as_ref().ok_or_else(|| {
                WorkError::refused("outstanding native assignment has no retained inputs")
            })?;
            if &active.role != role
                || assignment.procedure.as_deref() != procedure
                || assignment.args.as_deref() != args
                || assignment.brief != brief
            {
                return Err(WorkError::refused(
                    "an outstanding role attempt blocks changed inputs or another workspace role",
                ));
            }
            if assignment.runtime != runtime {
                return Err(WorkError::refused(
                    "outstanding reservation belongs to a different selected runtime",
                ));
            }
            let prior = prior_session(&record.bindings, role, active.attempt.number, &runtime);
            let mut result = assignment.clone();
            result.dispatch_allowed = active.attempt.no_start_reason.is_some();
            if result.dispatch_allowed {
                result.selection = native_selection(&s, role, procedure)?;
                let key = result.semantic_key.clone();
                s.commit("native dispatch retry admitted", |s| {
                    if let Some(b) = s.items[index]
                        .record
                        .bindings
                        .iter_mut()
                        .find(|b| b.attempt.semantic_key == key)
                    {
                        b.attempt.no_start_reason = None;
                        b.attempt.native_assignment = Some(result.clone());
                    }
                    Ok(())
                })?;
                dispatch_admitted(&s, index, &result)?;
            }
            return Ok(ReservedAttempt {
                assignment: result,
                prior_session: prior,
            });
        }
        let is_task = record.kind == instrukt_runner::interfaces::TodoKind::Task;
        let (lane, worktree, branch, base, assignment_kind) = if is_task {
            (
                instrukt_runner::interfaces::Lane::Work,
                None,
                None,
                None,
                AssignmentKind::Child,
            )
        } else {
            let driver = record
                .bindings
                .iter()
                .rev()
                .find(|b| {
                    b.attempt.assignment == AssignmentKind::Driver
                        && b.attempt.released_at.is_none()
                        && b.session == record.claim.as_ref().and_then(|c| c.session.clone())
                })
                .ok_or_else(|| {
                    WorkError::refused("claim-holding orchestrator has no recorded phase workspace")
                })?;
            let lane = driver
                .attempt
                .lane
                .unwrap_or(instrukt_runner::interfaces::Lane::Work);
            let path = driver
                .worktree
                .clone()
                .ok_or_else(|| WorkError::refused("todo workspace missing"))?;
            let branch = driver
                .attempt
                .branch
                .clone()
                .ok_or_else(|| WorkError::refused("todo branch missing"))?;
            clean(&path)?;
            if git::run(&path, ["branch", "--show-current"])? != branch {
                return Err(WorkError::refused(
                    "shared workspace is not on the recorded branch",
                ));
            }
            let canon = canonical(&path)?;
            let base = head(&path, "HEAD")?;
            (
                lane,
                Some(canon),
                Some(branch),
                Some(base),
                AssignmentKind::Workspace,
            )
        };
        let number = record
            .bindings
            .iter()
            .filter(|b| &b.role == role)
            .map(|b| b.attempt.number)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| WorkError::refused("role attempt counter exhausted"))?;
        let key = keyed::todo_key(
            project.slug.as_str(),
            record.id.as_str(),
            role.as_str(),
            number,
        );
        let prior = prior_session(&record.bindings, role, number, &runtime);
        let selection = native_selection(&s, role, procedure)?;
        let assignment = NativeAssignment {
            dispatcher: s.caller_session()?,
            selection,
            runtime: runtime.clone(),
            dispatch_allowed: true,
            brief: brief.into(),
            procedure: procedure.map(str::to_owned),
            args: args.map(str::to_owned),
            role: role.clone(),
            attempt: number,
            semantic_key: key.clone(),
            title: instrukt_runner::runtime::thread_title(
                &format!("{role} · {}", record.slug),
                &key,
            ),
            worktree: worktree.clone(),
            branch: branch.clone(),
            base: base.clone(),
        };
        let binding = Binding {
            role: role.clone(),
            session: None,
            worktree,
            attempt: Attempt {
                assignment: assignment_kind,
                lane: Some(lane),
                number,
                semantic_key: key,
                branch,
                base_head: base,
                runtime: Some(runtime),
                native_assignment: Some(assignment.clone()),
                ..Default::default()
            },
        };
        s.commit("native role reserved", |s| {
            s.items[index].record.bindings.push(binding);
            Ok(())
        })?;
        dispatch_admitted(&s, index, &assignment)?;
        Ok(ReservedAttempt {
            assignment,
            prior_session: prior,
        })
    }
    /// Bind the native result only after verifying the reserved shared placement.
    pub fn bind_attempt(
        &self,
        project: &ProjectRef,
        request: &NativeBinding<'_>,
    ) -> Result<(), WorkError> {
        let NativeBinding {
            todo,
            role,
            attempt,
            session,
            worktree,
            branch,
            base,
        } = *request;
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        orchestrator(&s, index)?;
        if s.caller_session()?.as_ref() == Some(session) {
            return Err(WorkError::refused(
                "native child identity must differ from its coordinating parent",
            ));
        }
        let runtime = instrukt_core::ids::RuntimeName::parse(s.config.runner_runtime()?.name())
            .map_err(|e| WorkError::refused(e.to_string()))?;
        if session.runtime != runtime {
            return Err(WorkError::refused(
                "child identity belongs to another runtime",
            ));
        }
        let binding = s.items[index]
            .record
            .bindings
            .iter()
            .find(|b| &b.role == role && b.attempt.number == attempt)
            .ok_or_else(|| WorkError::refused("no reserved role attempt"))?;
        let assignment = binding
            .attempt
            .native_assignment
            .as_ref()
            .ok_or_else(|| WorkError::refused("attempt is not a native reservation"))?;
        if assignment.runtime != runtime {
            return Err(WorkError::refused(
                "selected runtime differs from the reserved assignment",
            ));
        }
        if binding.session.as_ref().is_some_and(|id| id != session) {
            return Err(WorkError::refused(
                "native identity or shared placement differs from the reservation",
            ));
        }
        if let Some(expected_worktree) = &assignment.worktree {
            let path = worktree.unwrap_or(expected_worktree);
            if canonical(path)? != *expected_worktree
                || assignment.branch.as_deref() != branch
                || assignment.base.as_ref() != base
            {
                return Err(WorkError::refused(
                    "native identity or shared placement differs from the reservation",
                ));
            }
            if binding.session.as_ref() == Some(session) {
                return Ok(());
            }
            if binding.attempt.released_at.is_some() {
                return Err(WorkError::refused("attempt has been released"));
            }
            clean(path)?;
            if Some(head(path, "HEAD")?).as_ref() != base
                || Some(git::run(path, ["branch", "--show-current"])?.as_str()) != branch
            {
                return Err(WorkError::refused(
                    "native child must bind before work at the captured clean head",
                ));
            }
        } else {
            if worktree.is_some() || branch.is_some() || base.is_some() {
                return Err(WorkError::refused(
                    "worktree-less task assignment takes no worktree, branch, or base",
                ));
            }
            if binding.session.as_ref() == Some(session) {
                return Ok(());
            }
            if binding.attempt.released_at.is_some() {
                return Err(WorkError::refused("attempt has been released"));
            }
        }
        s.commit("native child bound", |s| {
            let b = s.items[index]
                .record
                .bindings
                .iter_mut()
                .find(|b| &b.role == role && b.attempt.number == attempt)
                .ok_or_else(|| WorkError::refused("reserved attempt missing"))?;
            b.session = Some(session.clone());
            Ok(())
        })?;
        Ok(())
    }
    pub fn resolve_native_attempt(
        &self,
        project: &ProjectRef,
        request: &AttemptResolution<'_>,
    ) -> Result<Outcome<Binding>, WorkError> {
        let AttemptResolution {
            todo,
            role,
            attempt,
            reason,
            evidence,
        } = *request;
        if reason.trim().is_empty() {
            return Err(WorkError::refused(
                "attempt resolution needs a nonempty reason",
            ));
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        orchestrator(&s, index)?;
        let pos = s.items[index]
            .record
            .bindings
            .iter()
            .position(|b| &b.role == role && b.attempt.number == attempt)
            .ok_or_else(|| WorkError::refused("no reserved role attempt"))?;
        let binding = &s.items[index].record.bindings[pos];
        let assignment = binding
            .attempt
            .native_assignment
            .as_ref()
            .ok_or_else(|| WorkError::refused("not a native assignment"))?;
        let mut next = binding.clone();
        match evidence {
            None => {
                if binding.session.is_some() || binding.attempt.released_at.is_some() {
                    return Err(WorkError::refused(
                        "a bound or released child cannot be declared not started",
                    ));
                }
                next.attempt.no_start_reason = Some(reason.into());
            }
            Some(e) => {
                let placement_matches = match &assignment.worktree {
                    Some(expected_wt) => {
                        let wt_ok = binding.attempt.released_at.is_some()
                            || e.worktree
                                .as_ref()
                                .map(|p| canonical(p))
                                .transpose()?
                                .as_ref()
                                == Some(expected_wt);
                        wt_ok && e.branch == assignment.branch
                    }
                    None => e.worktree.is_none() && e.branch.is_none() && e.head.is_none(),
                };
                if !e.stopped
                    || e.source.trim().is_empty()
                    || binding.session.as_ref() != Some(&e.session)
                    || !placement_matches
                {
                    return Err(WorkError::refused(
                        "failure requires native stopped-child evidence matching the binding",
                    ));
                }
                let encoded =
                    serde_json::to_string(e).map_err(|e| WorkError::refused(e.to_string()))?;
                instrukt_runner::sessions::Sessions::new(
                    self.home(),
                    &s.config,
                    self.env(),
                    self.runtimes(),
                )
                .record_capacity(&e.session);
                if binding.attempt.released_at.is_some() {
                    if binding.attempt.failure_workspace.as_deref() != Some(&encoded)
                        || binding.attempt.failure_reason.as_deref() != Some(reason)
                    {
                        return Err(WorkError::refused(
                            "failure replay differs from retained evidence",
                        ));
                    }
                    return Ok(Outcome {
                        value: binding.clone(),
                        reflection: s.status(index),
                        docs_changed: vec![],
                    });
                }
                if let Some(wt) = &e.worktree {
                    clean(wt)?;
                    if Some(head(wt, "HEAD")?) != e.head
                        || Some(git::run(wt, ["branch", "--show-current"])?) != e.branch
                    {
                        return Err(WorkError::refused(
                            "failed child workspace evidence differs from current shared placement",
                        ));
                    }
                }
                next.attempt.failure_reason = Some(reason.into());
                next.attempt.failure_head = e.head.clone();
                next.attempt.failure_workspace = Some(encoded);
                next.attempt.failed_at = Some(s.now);
                next.attempt.released_at = Some(s.now);
            }
        }
        s.commit("native attempt resolved", |s| {
            s.items[index].record.bindings[pos] = next.clone();
            Ok(())
        })?;
        Ok(Outcome {
            value: next,
            reflection: s.status(index),
            docs_changed: vec![],
        })
    }
}

/// The caller's open child or workspace attempt, if the stamp completes one.
pub(super) fn completion_binding(
    record: &TodoRecord,
    caller: Option<&SessionRef>,
    request: &super::StampRequest,
) -> Option<usize> {
    completes_attempt(request).then_some(())?;
    let caller = caller?;
    record.bindings.iter().rposition(|binding| {
        binding.is_open_role_attempt() && binding.session.as_ref() == Some(caller)
    })
}

pub(super) fn completes_attempt(request: &super::StampRequest) -> bool {
    use super::StampRequest;
    matches!(
        request,
        StampRequest::RoleComplete
            | StampRequest::BuildComplete
            | StampRequest::BuildVerdict { commit: None, .. }
            | StampRequest::PreparationVerdict { .. }
            | StampRequest::DeferralsProcessed
            | StampRequest::VerificationDisposition { .. }
            | StampRequest::DiagnosisSettled
            | StampRequest::DriftReviewed { .. }
    )
}

/// The head in the attempt's bound placement, if it has a workspace.
pub(super) fn completion_head(
    binding: &Binding,
    cwd: &Path,
) -> Result<Option<CommitSha>, WorkError> {
    let Some(path) = binding.worktree.as_deref() else {
        return if binding.attempt.assignment == AssignmentKind::Child {
            Ok(None)
        } else {
            Err(WorkError::refused("shared placement missing"))
        };
    };
    if !matches_placement(binding, cwd, path)? {
        return Err(WorkError::refused(
            "completion requires the bound worktree and branch",
        ));
    }
    clean(path)?;
    Ok(Some(head(path, "HEAD")?))
}

pub(super) fn matches_completion(binding: &Binding, cwd: &Path) -> Result<bool, WorkError> {
    let Some(path) = binding.worktree.as_deref() else {
        return Ok(binding.attempt.assignment == AssignmentKind::Child);
    };
    if !matches_placement(binding, cwd, path)?
        || binding.attempt.completed_head.as_ref() != Some(&head(path, "HEAD")?)
    {
        return Ok(false);
    }
    clean(path)?;
    Ok(true)
}

fn matches_placement(binding: &Binding, cwd: &Path, path: &Path) -> Result<bool, WorkError> {
    let Some(root) = git::worktree_root(cwd)? else {
        return Ok(false);
    };
    Ok(canonical(&root)? == canonical(path)?
        && binding.attempt.branch.as_deref()
            == Some(git::run(path, ["branch", "--show-current"])?.as_str()))
}

pub(super) fn readiness(
    record: &TodoRecord,
    cwd: &Path,
    root: &Path,
    irreversible_sign_off: bool,
) -> Result<CommitSha, WorkError> {
    if record.bindings.iter().any(Binding::is_open_role_attempt) {
        return Err(WorkError::refused(
            "outstanding workspace attempt blocks readiness",
        ));
    }
    require_prd_approval(record)?;
    require_irreversibility_sign_off(record, irreversible_sign_off)?;
    let (binding, path) = record
        .bindings
        .iter()
        .rev()
        .filter(|b| {
            record
                .branch
                .as_ref()
                .is_none_or(|branch| b.attempt.branch.as_ref() == Some(branch))
        })
        .find_map(|b| b.worktree.as_deref().map(|path| (b, path)))
        .ok_or_else(|| WorkError::refused("shared workspace missing"))?;
    let branch = binding
        .attempt
        .branch
        .as_deref()
        .ok_or_else(|| WorkError::refused("todo branch missing"))?;
    let candidate = head(path, "HEAD")?;
    clean(path)?;
    if !matches_placement(binding, cwd, path)?
        || head(root, branch)? != candidate
        || head(root, &format!("refs/remotes/origin/{branch}"))? != candidate
    {
        return Err(WorkError::refused(
            "readiness requires matching clean shared, local and published candidate",
        ));
    }
    crate::workflow::check_handoff_evidence(record, root, &candidate)?;
    Ok(candidate)
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceEntry {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<instrukt_core::config::AgentSelection>,
    pub key: String,
    pub from: String,
    pub branch: String,
    pub base: CommitSha,
    pub worktree: Option<PathBuf>,
    pub admitted: bool,
}
fn claimed_elsewhere() -> WorkError {
    WorkError::refused(
        "work is already claimed; await its verified startup binding or resume its current orchestrator",
    )
}

/// The todo's recorded orchestrator: its latest driver binding for `role`
/// that has not failed, released or not. A later binding, including an
/// unbound runner reservation, supersedes an earlier session's.
fn recorded_driver<'a>(record: &'a TodoRecord, role: &RoleName) -> Option<&'a Binding> {
    record.bindings.iter().rev().find(|b| {
        super::_ports::matches_driver_role(&b.role, role)
            && b.attempt.assignment == AssignmentKind::Driver
            && b.attempt.failed_at.is_none()
    })
}

/// Whether `b` is `caller`'s own placement: bound to that session, in the
/// registered worktree `path` (compared canonically, so a symlinked stored
/// path matches) on `branch`.
fn own_placement(
    b: &Binding,
    caller: Option<&SessionRef>,
    path: Option<&Path>,
    branch: &str,
) -> Result<bool, WorkError> {
    let (Some(caller), Some(path), Some(tree)) = (caller, path, b.worktree.as_deref()) else {
        return Ok(false);
    };
    Ok(b.session.as_ref() == Some(caller)
        && b.attempt.branch.as_deref() == Some(branch)
        && tree.is_dir()
        && canonical(tree)? == canonical(path)?)
}

/// What the record alone decides about an orchestrator's workspace entry,
/// before any Git inspection: the role's driver bindings, and whether the
/// caller would take up this computer's unassigned runner claim.
struct DriverClaim<'a> {
    record: &'a TodoRecord,
    role: &'a RoleName,
    caller: Option<&'a SessionRef>,
    /// The caller would take up this computer's unassigned runner claim,
    /// which admits only the todo's recorded orchestrator.
    takeover: bool,
    /// The role's latest unreleased driver binding.
    existing: Option<&'a Binding>,
    /// The todo's recorded orchestrator, released or not.
    recorded: Option<&'a Binding>,
}

impl DriverClaim<'_> {
    /// The phase branch: the current driver's, else the recorded driver's,
    /// else the work branch derived from `todo`.
    fn branch(&self, todo: &TodoSlug) -> String {
        self.existing
            .or(self.recorded)
            .and_then(|b| b.attempt.branch.clone())
            .unwrap_or_else(|| format!("{todo}/work"))
    }
}

/// The claim gate of an orchestrator's workspace entry. A claim admits its
/// own session on its computer. This computer's unassigned claim — the
/// runner's pickup — admits only the todo's recorded orchestrator, which
/// [`admit_driver`] decides once the placement is known.
fn driver_claim<'a>(
    record: &'a TodoRecord,
    role: &'a RoleName,
    machine: &MachineId,
    caller: Option<&'a SessionRef>,
) -> Result<DriverClaim<'a>, WorkError> {
    let takeover = match &record.claim {
        None => false,
        Some(claim) if claim.machine == *machine && caller.is_some() => {
            if claim.session.as_ref() == caller {
                false
            } else if claim.session.is_none() {
                true
            } else {
                return Err(claimed_elsewhere());
            }
        }
        Some(_) => return Err(claimed_elsewhere()),
    };
    let existing = record.bindings.iter().rev().find(|b| {
        super::_ports::matches_driver_role(&b.role, role)
            && b.attempt.assignment == AssignmentKind::Driver
            && b.attempt.released_at.is_none()
    });
    Ok(DriverClaim {
        record,
        role,
        caller,
        takeover,
        existing,
        recorded: recorded_driver(record, role),
    })
}

/// Where the phase branch's registered linked worktree is, relative to the
/// caller's worktree.
struct Placement {
    branch: String,
    /// The branch's registered linked worktree, if any.
    path: Option<PathBuf>,
    /// The caller's worktree root.
    root: PathBuf,
    /// The caller stands in the branch's registered worktree.
    in_workspace: bool,
}

/// Resolve `branch`'s registered linked worktree in `project_root` and
/// whether `cwd` stands in it.
fn placement(project_root: &Path, branch: String, cwd: &Path) -> Result<Placement, WorkError> {
    let listing = git::run(project_root, ["worktree", "list", "--porcelain"])?;
    let path = listing
        .split("\n\n")
        .find(|entry| {
            entry
                .lines()
                .any(|line| line == format!("branch refs/heads/{branch}"))
        })
        .and_then(|entry| {
            entry
                .lines()
                .find_map(|line| line.strip_prefix("worktree "))
        })
        .map(PathBuf::from);
    let root =
        git::worktree_root(cwd)?.ok_or_else(|| WorkError::refused("caller outside a worktree"))?;
    let in_workspace = match &path {
        Some(path) => canonical(path)? == canonical(&root)?,
        None => false,
    };
    Ok(Placement {
        branch,
        path,
        root,
        in_workspace,
    })
}

/// How an orchestrator's workspace entry is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admission {
    /// Not admitted: the entry describes the phase for native placement.
    Describe,
    /// Admitted on native placement evidence; the entry records a new
    /// driver binding.
    Place,
    /// Admitted as the session already bound in its own placement;
    /// `reopen` reopens the recorded orchestrator's released binding.
    Bound { reopen: bool },
}

/// An admission decision with the attempt the entry continues or opens.
struct EntryAdmission<'a> {
    admission: Admission,
    /// The driver binding the entry continues, if any.
    driver: Option<&'a Binding>,
    number: u64,
    key: String,
}

/// Admit an orchestrator into the phase's placement under `runtime`.
/// Placement evidence must match the recorded phase assignment. Without
/// it, a caller in the workspace is admitted only as the session already
/// bound there or as the todo's recorded orchestrator resuming its own
/// placement — the one caller that may take up this computer's unassigned
/// runner claim; a caller outside it is described the phase to place.
fn admit_driver<'a>(
    claim: DriverClaim<'a>,
    placement: &Placement,
    evidence: Option<&DriverPlacement>,
    runtime: &instrukt_core::ids::RuntimeName,
    project: &str,
) -> Result<EntryAdmission<'a>, WorkError> {
    let DriverClaim {
        record,
        role,
        caller,
        takeover,
        existing,
        recorded,
    } = claim;
    let Placement {
        branch,
        path,
        root,
        in_workspace,
    } = placement;
    // The recorded orchestrator resumes in its own placement: its
    // binding was bound from verified native placement, so the same
    // session in the same worktree, branch and runtime needs no new proof.
    let resumable = match recorded {
        Some(b) if *in_workspace && own_placement(b, caller, path.as_deref(), branch)? => {
            b.attempt.runtime.as_ref() == Some(runtime)
        }
        _ => false,
    };
    if takeover && !resumable {
        return Err(claimed_elsewhere());
    }
    // A recorded orchestrator of another driver role (a retired one) that
    // resumes its own placement with evidence would be recorded in the
    // requested role beside its own binding, and its session would then
    // resolve to no assignment. Its door is the reopen of that binding.
    if let Some(held) = recorded
        .filter(|b| evidence.is_some() && resumable && existing.is_none() && b.role != *role)
    {
        return Err(WorkError::refused(format!(
            "this session is the todo's recorded orchestrator on `{}`; placement evidence would also record it as `{role}`, a second assignment it could not resolve, so nothing was written. Enter again from this worktree without --placement-evidence: that reopens its recorded binding",
            held.attempt.semantic_key
        )));
    }
    // Without evidence, a released recorded binding is reopened rather
    // than followed by a new attempt, as dispatch resumes a retained driver.
    let reopen = evidence.is_none() && existing.is_none() && resumable;
    let driver = if reopen { recorded } else { existing };
    let number = driver.map(|b| b.attempt.number).unwrap_or_else(|| {
        record
            .bindings
            .iter()
            .filter(|b| b.role == *role)
            .map(|b| b.attempt.number)
            .max()
            .unwrap_or(0)
            + 1
    });
    let key = driver
        .map(|b| b.attempt.semantic_key.clone())
        .unwrap_or_else(|| keyed::todo_key(project, record.id.as_str(), role.as_str(), number));
    let already_bound = *in_workspace
        && match driver {
            Some(b) => own_placement(b, caller, path.as_deref(), branch)?,
            None => false,
        };
    let admission = if let Some(proof) = evidence {
        let caller = caller.ok_or_else(|| {
            WorkError::refused(
                "placement evidence must be recorded from its selected-runtime caller",
            )
        })?;
        if !in_workspace
            || &proof.session != caller
            || proof.key != key
            || proof.branch != *branch
            || proof.source.trim().is_empty()
            || path.as_ref().map(|p| canonical(p)).transpose()? != Some(canonical(&proof.worktree)?)
            || head(root, "HEAD")? != proof.head
        {
            return Err(WorkError::refused(
                "native placement evidence differs from the recorded phase assignment",
            ));
        }
        if driver
            .and_then(|b| b.session.as_ref())
            .is_some_and(|bound| bound != caller)
        {
            return Err(WorkError::refused("phase is bound to another orchestrator"));
        }
        clean(root)?;
        if already_bound {
            Admission::Bound { reopen }
        } else {
            Admission::Place
        }
    } else if already_bound {
        Admission::Bound { reopen }
    } else if *in_workspace {
        return Err(WorkError::refused(
            "Git cwd alone does not bind an orchestrator; supply --placement-evidence with native session, key, title, recorded worktree, branch, head and source",
        ));
    } else {
        Admission::Describe
    };
    Ok(EntryAdmission {
        admission,
        driver,
        number,
        key,
    })
}

impl Work {
    /// Describe a derived phase branch without creating it or switching the canonical checkout. A caller
    /// is admitted only in that branch's registered linked worktree: with native placement evidence,
    /// as the session already bound there, or as the todo's recorded orchestrator resuming its own
    /// released binding (which also takes up this computer's unassigned runner claim).
    pub fn workspace_entry(
        &self,
        project: &ProjectRef,
        request: &WorkspaceRequest<'_>,
    ) -> Result<Option<WorkspaceEntry>, WorkError> {
        let WorkspaceRequest {
            todo,
            role,
            cwd,
            evidence,
        } = *request;
        let mut s = Session::open(self, project)?;
        let index = match s.find(todo, true) {
            Some(index) => index,
            None => s.enter(todo)?,
        };
        let machine = s.machine()?;
        let caller = s.caller_session()?;
        // Resolving the caller already read the runner runtime.
        let runtime = instrukt_core::ids::RuntimeName::parse(s.config.runner_runtime()?.name())
            .map_err(|e| WorkError::refused(e.to_string()))?;
        let record = &s.items[index].record;
        if record.status != TodoStatus::Active
            || record.kind == instrukt_runner::interfaces::TodoKind::Task
        {
            return Ok(None);
        }
        if record.hold.is_some() {
            return Err(WorkError::refused("held work admits no orchestrator entry"));
        }
        let claim = driver_claim(record, role, &machine, caller.as_ref())?;
        let branch = claim.branch(todo);
        let default = instrukt_core::github::default_branch(&project.root)?;
        let placement = placement(&project.root, branch, cwd)?;
        let entry = admit_driver(claim, &placement, evidence, &runtime, project.slug.as_str())?;
        let title = entry
            .driver
            .and_then(|b| b.attempt.native_placement.as_ref())
            .map(|p| p.title.clone())
            .unwrap_or_else(|| {
                instrukt_runner::runtime::thread_title(&format!("{role} · {todo}"), &entry.key)
            });
        let EntryAdmission {
            admission,
            number,
            key,
            ..
        } = entry;
        let Placement { branch, path, .. } = placement;
        let lane = instrukt_runner::interfaces::Lane::Work;
        let admitted = admission != Admission::Describe;
        if !admitted
            && git::succeeds(
                &project.root,
                [
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )?
        {
            return Err(WorkError::refused(format!(
                "branch `{branch}` already exists; resume its recorded orchestrator or resolve its existing worktree before creation"
            )));
        }
        let (from, base) = if let Admission::Bound { .. } = admission {
            (format!("origin/{default}"), head(&project.root, &branch)?)
        } else {
            let (from, base) = phase_base(&project.root, &branch)?;
            (
                from,
                if admitted {
                    head(&project.root, &branch)?
                } else {
                    base
                },
            )
        };
        if admission == (Admission::Bound { reopen: true }) {
            s.commit("resume recorded driver", |s| {
                let binding = s.items[index]
                    .record
                    .bindings
                    .iter_mut()
                    .find(|b| b.attempt.semantic_key == key)
                    .ok_or_else(|| WorkError::refused("recorded phase disappeared"))?;
                binding.attempt.released_at = None;
                Ok(())
            })?;
        }
        if admission == Admission::Place {
            let now = s.now;
            s.commit("todo workspace placement", |s| {
                let record = &mut s.items[index].record;
                // Retire any unreleased legacy prepare-orchestrator driver binding
                // (and any unbound legacy work-orchestrator reservation) now that
                // the unified todo-orchestrator owns `<slug>/work`.
                for b in &mut record.bindings {
                    if b.attempt.assignment == AssignmentKind::Driver
                        && b.attempt.released_at.is_none()
                        && (b.role.as_str() == "prepare-orchestrator"
                            || (b.role.as_str() == "work-orchestrator" && b.session.is_none()))
                    {
                        b.attempt.released_at = Some(now);
                    }
                }
                record.bindings.push(Binding {
                    role: role.clone(),
                    session: caller.clone(),
                    worktree: path.clone(),
                    attempt: Attempt {
                        runtime: Some(runtime),
                        native_placement: evidence.cloned(),
                        assignment: AssignmentKind::Driver,
                        lane: Some(lane),
                        number,
                        semantic_key: key.clone(),
                        branch: Some(branch.clone()),
                        base_head: Some(base.clone()),
                        ..Default::default()
                    },
                });
                Ok(())
            })?;
        }
        let selection = if admitted {
            None
        } else {
            let domain = s.config.workflow_domain()?;
            let procedure = instrukt_core::index::GlobalIndex::load_readable(s.home())
                .map_err(|error| WorkError::refused(error.to_string()))?
                .and_then(|index| {
                    index
                        .snippets
                        .into_iter()
                        .find(|entry| {
                            entry.role.as_deref() == Some(role.as_str())
                                && entry.domain == domain.as_str()
                        })
                        .map(|entry| entry.id.to_string())
                });
            native_selection(&s, role, procedure.as_deref())?
        };
        Ok(Some(WorkspaceEntry {
            title,
            selection,
            key,
            from,
            branch,
            base,
            worktree: path,
            admitted,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::Actor;
    use crate::work::_model::SCHEMA;
    use crate::work::{Claim, TodoId};
    use instrukt_core::{ids::ProjectSlug, machine::MachineId};
    use instrukt_runner::interfaces::{CatchUp, TodoKind};

    fn session(name: &str) -> SessionRef {
        SessionRef::parse(&format!("t3:{name}")).unwrap()
    }

    fn base_record() -> TodoRecord {
        TodoRecord {
            schema: SCHEMA,
            id: TodoId::parse(&"11".repeat(16)).unwrap(),
            project: ProjectSlug::parse("demo").unwrap(),
            slug: TodoSlug::parse("bug-fix").unwrap(),
            prior_slugs: Vec::new(),
            kind: TodoKind::Bug,
            status: TodoStatus::Active,
            created: jiff::Timestamp::from_second(1).unwrap(),
            created_by: Actor::Person { name: "dev".into() },
            human_involved: None,
            revision: 1,
            sequence: 1,
            artifacts: Vec::new(),
            stamps: Vec::new(),
            claim: Some(Claim {
                machine: MachineId::parse("0123456789abcdef").unwrap(),
                session: Some(session("driver-1")),
                at: jiff::Timestamp::from_second(1).unwrap(),
            }),
            bindings: Vec::new(),
            hold: None,
            hold_history: Vec::new(),
            label_actions: Vec::new(),
            after: Vec::new(),
            group: None,
            schedule: None,
            catch_up: CatchUp::Once,
            branch: None,
            delivery: None,
            removal: None,
        }
    }

    fn worker_binding(role: &str, number: u64, bound: Option<SessionRef>) -> Binding {
        Binding {
            role: RoleName::parse(role).unwrap(),
            session: bound,
            worktree: None,
            attempt: Attempt {
                assignment: AssignmentKind::Workspace,
                number,
                semantic_key: format!("demo/bug-fix:{role}:{number}"),
                ..Default::default()
            },
        }
    }

    fn t3_runtime() -> instrukt_core::ids::RuntimeName {
        instrukt_core::ids::RuntimeName::parse("t3").unwrap()
    }

    #[test]
    fn prior_session_is_the_roles_latest_earlier_bound_attempt() {
        let bindings = [
            worker_binding("planner", 1, Some(session("planner-1"))),
            worker_binding("planner", 2, Some(session("planner-2"))),
            worker_binding("planner", 3, Some(session("planner-3"))),
            worker_binding("plan-reviewer", 4, Some(session("reviewer-4"))),
        ];
        let planner = RoleName::parse("planner").unwrap();
        let prior = prior_session(&bindings, &planner, 3, &t3_runtime());
        assert_eq!(
            prior.map(|p| (p.session, p.attempt)),
            Some((session("planner-2"), 2))
        );
    }

    #[test]
    fn prior_session_is_absent_when_no_earlier_attempt_of_the_role_was_bound() {
        let bindings = [
            worker_binding("planner", 1, None),
            worker_binding("plan-reviewer", 1, Some(session("reviewer-1"))),
        ];
        let planner = RoleName::parse("planner").unwrap();
        assert_eq!(prior_session(&bindings, &planner, 2, &t3_runtime()), None);
    }

    #[test]
    fn prior_session_names_a_carried_forward_worker_binding_without_its_unrecorded_facts() {
        let planner = RoleName::parse("planner").unwrap();
        let mut migrated = worker_binding("planner", 1, Some(session("planner-1")));
        migrated.attempt.assignment = AssignmentKind::Unspecified;
        let prior = prior_session(&[migrated], &planner, 2, &t3_runtime());
        assert_eq!(
            prior,
            Some(PriorSession {
                session: session("planner-1"),
                attempt: 1,
                selection: None,
                dispatcher: None,
            })
        );
    }

    #[test]
    fn prior_session_carries_the_dispatcher_its_attempt_recorded() {
        let planner = RoleName::parse("planner").unwrap();
        let mut bound = worker_binding("planner", 1, Some(session("planner-1")));
        bound.attempt.native_assignment = Some(NativeAssignment {
            dispatcher: Some(session("lead-1")),
            selection: None,
            runtime: t3_runtime(),
            dispatch_allowed: true,
            brief: "Plan the change.".into(),
            procedure: None,
            args: None,
            role: planner.clone(),
            attempt: 1,
            semantic_key: "demo/bug-fix:planner:1".into(),
            title: "planner".into(),
            worktree: None,
            branch: None,
            base: None,
        });
        let prior = prior_session(&[bound], &planner, 2, &t3_runtime());
        assert_eq!(prior.and_then(|p| p.dispatcher), Some(session("lead-1")));
    }

    /// A clean shared worktree on branch `work`: the head an attempt
    /// captured, and the head one further commit moved it to.
    fn shared_worktree() -> (tempfile::TempDir, CommitSha, CommitSha) {
        let repo = tempfile::tempdir().unwrap();
        let dir = repo.path();
        for args in [
            &["init", "-q", "-b", "work"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.com"],
            &["config", "commit.gpgsign", "false"],
            &["commit", "-q", "--allow-empty", "-m", "captured"],
        ] {
            git::run(dir, args.iter().copied()).unwrap();
        }
        let captured = head(dir, "HEAD").unwrap();
        git::run(dir, ["commit", "-q", "--allow-empty", "-m", "moved"]).unwrap();
        let moved = head(dir, "HEAD").unwrap();
        (repo, captured, moved)
    }

    /// A record whose one attempt of `role`, bound to `bound`, shares
    /// `tree` on branch `work` from the captured head `base`.
    fn shared_record(role: &str, bound: &str, tree: &Path, base: &CommitSha) -> TodoRecord {
        let mut binding = worker_binding(role, 1, Some(session(bound)));
        binding.worktree = Some(tree.to_path_buf());
        binding.attempt.branch = Some("work".into());
        binding.attempt.base_head = Some(base.clone());
        TodoRecord {
            bindings: vec![binding],
            ..base_record()
        }
    }

    #[test]
    fn a_workspace_attempt_completes_at_its_current_clean_head() {
        let (repo, captured, moved) = shared_worktree();
        let record = shared_record("worker", "worker-1", repo.path(), &captured);
        let request = crate::work::StampRequest::DeferralsProcessed;
        assert_eq!(
            completion_binding(&record, Some(&session("worker-1")), &request),
            Some(0)
        );
        assert_eq!(
            completion_binding(&record, Some(&session("another-session")), &request),
            None
        );
        assert_eq!(
            completion_binding(
                &record,
                Some(&session("worker-1")),
                &crate::work::StampRequest::FinalizeReady
            ),
            None
        );
        assert_eq!(
            completion_head(&record.bindings[0], repo.path()).unwrap(),
            Some(moved)
        );
        std::fs::write(repo.path().join("uncommitted"), "pending").unwrap();
        assert!(matches!(
            completion_head(&record.bindings[0], repo.path()),
            Err(WorkError::Refused(_))
        ));
    }

    fn this_machine() -> MachineId {
        // The computer `base_record`'s claim is held on.
        MachineId::parse("0123456789abcdef").unwrap()
    }

    fn orchestrator_role() -> RoleName {
        RoleName::parse("todo-orchestrator").unwrap()
    }

    /// A todo-orchestrator driver attempt bound to `bound` in `tree` on
    /// branch `work`, recorded under the T3 runtime.
    fn driver_binding(bound: &str, tree: &Path, released: bool) -> Binding {
        Binding {
            role: orchestrator_role(),
            session: Some(session(bound)),
            worktree: Some(tree.to_path_buf()),
            attempt: Attempt {
                runtime: Some(t3_runtime()),
                assignment: AssignmentKind::Driver,
                number: 1,
                semantic_key: "demo/bug-fix:todo-orchestrator:1".into(),
                branch: Some("work".into()),
                released_at: released.then(|| jiff::Timestamp::from_second(4).unwrap()),
                ..Default::default()
            },
        }
    }

    /// A record whose claim, when present, is this computer's unassigned
    /// runner claim.
    fn runner_claimed(mut record: TodoRecord) -> TodoRecord {
        if let Some(claim) = record.claim.as_mut() {
            claim.session = None;
        }
        record
    }

    /// The caller standing in `tree`, the registered worktree of `work`.
    fn in_workspace(tree: &Path) -> Placement {
        Placement {
            branch: "work".into(),
            path: Some(tree.to_path_buf()),
            root: tree.to_path_buf(),
            in_workspace: true,
        }
    }

    fn decide<'a>(
        record: &'a TodoRecord,
        role: &'a RoleName,
        caller: Option<&'a SessionRef>,
        placement: &Placement,
        evidence: Option<&DriverPlacement>,
    ) -> Result<EntryAdmission<'a>, WorkError> {
        let claim = driver_claim(record, role, &this_machine(), caller)?;
        admit_driver(claim, placement, evidence, &t3_runtime(), "demo")
    }

    fn admission_of(result: Result<EntryAdmission<'_>, WorkError>) -> Option<Admission> {
        result.ok().map(|entry| entry.admission)
    }

    #[test]
    fn driver_claim_admits_the_claim_holders_own_session_without_takeover() {
        let record = base_record();
        let role = orchestrator_role();
        let caller = session("driver-1");
        let claim = driver_claim(&record, &role, &this_machine(), Some(&caller)).unwrap();
        assert!(!claim.takeover);
    }

    #[test]
    fn driver_claim_marks_this_computers_unassigned_claim_for_takeover() {
        let record = runner_claimed(base_record());
        let role = orchestrator_role();
        let caller = session("driver-1");
        let claim = driver_claim(&record, &role, &this_machine(), Some(&caller)).unwrap();
        assert!(claim.takeover);
    }

    #[test]
    fn driver_claim_refuses_a_claim_held_by_another_session() {
        let record = base_record();
        let role = orchestrator_role();
        let caller = session("other-session");
        assert!(matches!(
            driver_claim(&record, &role, &this_machine(), Some(&caller)),
            Err(WorkError::Refused(_))
        ));
    }

    #[test]
    fn driver_claim_refuses_a_claim_held_on_another_computer() {
        let record = base_record();
        let role = orchestrator_role();
        let caller = session("driver-1");
        let elsewhere = MachineId::parse("fedcba9876543210").unwrap();
        assert!(matches!(
            driver_claim(&record, &role, &elsewhere, Some(&caller)),
            Err(WorkError::Refused(_))
        ));
    }

    #[test]
    fn driver_claim_refuses_a_callerless_entry_into_claimed_work() {
        let record = base_record();
        let role = orchestrator_role();
        assert!(matches!(
            driver_claim(&record, &role, &this_machine(), None),
            Err(WorkError::Refused(_))
        ));
    }

    #[test]
    fn driver_claim_branch_continues_the_recorded_drivers_branch() {
        let tree = tempfile::tempdir().unwrap();
        let mut record = base_record();
        record
            .bindings
            .push(driver_binding("driver-1", tree.path(), true));
        let role = orchestrator_role();
        let caller = session("driver-1");
        let claim = driver_claim(&record, &role, &this_machine(), Some(&caller)).unwrap();
        assert_eq!(claim.branch(&record.slug), "work");
    }

    #[test]
    fn driver_claim_branch_derives_the_work_branch_without_a_driver() {
        let record = base_record();
        let role = orchestrator_role();
        let caller = session("driver-1");
        let claim = driver_claim(&record, &role, &this_machine(), Some(&caller)).unwrap();
        assert_eq!(claim.branch(&record.slug), "bug-fix/work");
    }

    #[test]
    fn admission_describes_a_new_attempt_to_a_caller_outside_the_workspace() {
        let record = base_record();
        let role = orchestrator_role();
        let caller = session("driver-1");
        let outside = Placement {
            branch: "bug-fix/work".into(),
            path: None,
            root: PathBuf::from("/nonexistent"),
            in_workspace: false,
        };
        let entry = decide(&record, &role, Some(&caller), &outside, None).unwrap();
        assert_eq!(entry.admission, Admission::Describe);
        assert!(entry.driver.is_none());
        assert_eq!(entry.number, 1);
        assert_eq!(
            entry.key,
            keyed::todo_key("demo", record.id.as_str(), "todo-orchestrator", 1)
        );
    }

    #[test]
    fn admission_refuses_an_unbound_caller_in_the_workspace_without_evidence() {
        let (repo, _, _) = shared_worktree();
        let record = base_record();
        let role = orchestrator_role();
        let caller = session("driver-1");
        assert!(matches!(
            decide(
                &record,
                &role,
                Some(&caller),
                &in_workspace(repo.path()),
                None
            ),
            Err(WorkError::Refused(_))
        ));
    }

    #[test]
    fn admission_admits_the_session_already_bound_in_its_placement() {
        let (repo, _, _) = shared_worktree();
        let mut record = base_record();
        record
            .bindings
            .push(driver_binding("driver-1", repo.path(), false));
        let role = orchestrator_role();
        let caller = session("driver-1");
        let entry = decide(
            &record,
            &role,
            Some(&caller),
            &in_workspace(repo.path()),
            None,
        )
        .unwrap();
        assert_eq!(entry.admission, Admission::Bound { reopen: false });
        assert_eq!(entry.key, "demo/bug-fix:todo-orchestrator:1");
    }

    #[test]
    fn admission_reopens_the_recorded_orchestrators_released_binding() {
        let (repo, _, _) = shared_worktree();
        let mut record = base_record();
        record
            .bindings
            .push(driver_binding("driver-1", repo.path(), true));
        let role = orchestrator_role();
        let caller = session("driver-1");
        let entry = decide(
            &record,
            &role,
            Some(&caller),
            &in_workspace(repo.path()),
            None,
        )
        .unwrap();
        assert_eq!(entry.admission, Admission::Bound { reopen: true });
        assert_eq!(entry.number, 1);
        assert_eq!(entry.key, "demo/bug-fix:todo-orchestrator:1");
    }

    #[test]
    fn admission_lets_the_recorded_orchestrator_take_up_the_unassigned_runner_claim() {
        let (repo, _, _) = shared_worktree();
        let mut record = runner_claimed(base_record());
        record
            .bindings
            .push(driver_binding("driver-1", repo.path(), true));
        let role = orchestrator_role();
        let caller = session("driver-1");
        assert_eq!(
            admission_of(decide(
                &record,
                &role,
                Some(&caller),
                &in_workspace(repo.path()),
                None
            )),
            Some(Admission::Bound { reopen: true })
        );
    }

    #[test]
    fn admission_refuses_a_runner_claim_takeover_by_another_session() {
        let (repo, _, _) = shared_worktree();
        let mut record = runner_claimed(base_record());
        record
            .bindings
            .push(driver_binding("driver-1", repo.path(), true));
        let role = orchestrator_role();
        let caller = session("other-session");
        assert!(matches!(
            decide(
                &record,
                &role,
                Some(&caller),
                &in_workspace(repo.path()),
                None
            ),
            Err(WorkError::Refused(_))
        ));
    }

    #[test]
    fn admission_does_not_resume_a_recorded_binding_without_its_runtime() {
        let (repo, _, _) = shared_worktree();
        let mut record = base_record();
        let mut legacy = driver_binding("driver-1", repo.path(), true);
        legacy.attempt.runtime = None;
        record.bindings.push(legacy);
        let role = orchestrator_role();
        let caller = session("driver-1");
        assert!(matches!(
            decide(
                &record,
                &role,
                Some(&caller),
                &in_workspace(repo.path()),
                None
            ),
            Err(WorkError::Refused(_))
        ));
    }

    /// Native placement evidence for `caller` in `tree` at its head, for
    /// the record's first new todo-orchestrator attempt.
    fn placement_evidence(record: &TodoRecord, caller: &str, tree: &Path) -> DriverPlacement {
        let key = keyed::todo_key("demo", record.id.as_str(), "todo-orchestrator", 1);
        DriverPlacement {
            title: "todo-orchestrator · bug-fix".into(),
            session: session(caller),
            key,
            worktree: tree.to_path_buf(),
            branch: "work".into(),
            head: head(tree, "HEAD").unwrap(),
            source: "native".into(),
        }
    }

    #[test]
    fn admission_places_a_caller_on_matching_native_evidence() {
        let (repo, _, _) = shared_worktree();
        let record = base_record();
        let role = orchestrator_role();
        let caller = session("driver-1");
        let proof = placement_evidence(&record, "driver-1", repo.path());
        assert_eq!(
            admission_of(decide(
                &record,
                &role,
                Some(&caller),
                &in_workspace(repo.path()),
                Some(&proof)
            )),
            Some(Admission::Place)
        );
    }

    #[test]
    fn admission_refuses_evidence_that_differs_from_the_recorded_assignment() {
        let (repo, _, _) = shared_worktree();
        let record = base_record();
        let role = orchestrator_role();
        let caller = session("driver-1");
        let mut proof = placement_evidence(&record, "driver-1", repo.path());
        proof.key = "demo/bug-fix:todo-orchestrator:9".into();
        assert!(matches!(
            decide(
                &record,
                &role,
                Some(&caller),
                &in_workspace(repo.path()),
                Some(&proof)
            ),
            Err(WorkError::Refused(_))
        ));
    }

    #[test]
    fn admission_refuses_evidence_while_the_phase_is_bound_to_another_orchestrator() {
        let (repo, _, _) = shared_worktree();
        let mut record = base_record();
        record
            .bindings
            .push(driver_binding("other-session", repo.path(), false));
        let role = orchestrator_role();
        let caller = session("driver-1");
        let mut proof = placement_evidence(&record, "driver-1", repo.path());
        proof.key = "demo/bug-fix:todo-orchestrator:1".into();
        assert!(matches!(
            decide(
                &record,
                &role,
                Some(&caller),
                &in_workspace(repo.path()),
                Some(&proof)
            ),
            Err(WorkError::Refused(_))
        ));
    }

    /// The released driver binding of the retired `work-orchestrator` role,
    /// bound to `bound` in `tree`.
    fn retired_driver_binding(bound: &str, tree: &Path) -> Binding {
        let mut binding = driver_binding(bound, tree, true);
        binding.role = RoleName::parse("work-orchestrator").unwrap();
        binding.attempt.semantic_key = "demo/bug-fix:work-orchestrator:1".into();
        binding
    }

    #[test]
    fn admission_refuses_evidence_from_the_retired_role_recorded_orchestrator() {
        let (repo, _, _) = shared_worktree();
        let mut record = base_record();
        record
            .bindings
            .push(retired_driver_binding("driver-1", repo.path()));
        let role = orchestrator_role();
        let caller = session("driver-1");
        let proof = placement_evidence(&record, "driver-1", repo.path());
        assert!(matches!(
            decide(
                &record,
                &role,
                Some(&caller),
                &in_workspace(repo.path()),
                Some(&proof)
            ),
            Err(WorkError::Refused(_))
        ));
    }

    #[test]
    fn admission_reopens_the_retired_role_recorded_orchestrator_without_evidence() {
        let (repo, _, _) = shared_worktree();
        let mut record = base_record();
        record
            .bindings
            .push(retired_driver_binding("driver-1", repo.path()));
        let role = orchestrator_role();
        let caller = session("driver-1");
        let entry = decide(
            &record,
            &role,
            Some(&caller),
            &in_workspace(repo.path()),
            None,
        )
        .unwrap();
        assert_eq!(entry.admission, Admission::Bound { reopen: true });
        assert_eq!(entry.key, "demo/bug-fix:work-orchestrator:1");
    }

    #[test]
    fn admission_refuses_evidence_without_a_caller() {
        let (repo, _, _) = shared_worktree();
        let mut record = base_record();
        record.claim = None;
        let role = orchestrator_role();
        let proof = placement_evidence(&record, "driver-1", repo.path());
        assert!(matches!(
            decide(
                &record,
                &role,
                None,
                &in_workspace(repo.path()),
                Some(&proof)
            ),
            Err(WorkError::Refused(_))
        ));
    }
}
