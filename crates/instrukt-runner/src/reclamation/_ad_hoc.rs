//! Waiting and post-merge mechanical reclamation for submitted ad-hoc worktrees
//! (`project/instrukt/spec/feature/runner/worktree-reclamation`).
//! Runs strictly on the deferred path under non-blocking `state/worktree-release.lock`
//! (`worktree-release` -> `writer` lock order, outside `state/runner.lock`).

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use instrukt_core::config::{Admitted, Env, RegenerablePath};
use instrukt_core::fsx::{self, LockGuard};
use instrukt_core::git::{
    self, MoveAsideKeep, MoveRemoveOutcome, OriginBranchOutcome, Worktree, WorktreeKept,
};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_runtime::{RuntimeAdapter, RuntimeError, WorktreeActivity};
use sha2::Digest as _;

use crate::interfaces::{ProjectRef, RunnerWiring, TodoWorkspaceOwnership};
use crate::runner::Considered;
use crate::worktree_submission::{self, WorktreeSubmission};

use super::_observations::{AdHocError, AdHocHold, PassObservations};
use super::{
    Left, PressureBudget, PressureReport, Reported, delete, examine, fresh_staging_with, staged_key,
};

const WAITING_PREFIX: &str = ".instrukt-arg-";
const MOVE_PREFIX: &str = ".instrukt-ar-";

struct WaitingRun<'a> {
    adapter: Result<&'a dyn RuntimeAdapter, &'a str>,
    reported: &'a mut Reported,
    observations: &'a mut PassObservations,
    budget: Option<&'a PressureBudget>,
}

#[derive(Clone)]
pub(super) struct AdHocProject {
    pub(super) project: ProjectRef,
    pub(super) reclamation: bool,
    pub(super) regenerable: Vec<RegenerablePath>,
}

pub(super) struct AdHocContext {
    pub(super) home: Home,
    pub(super) env: Env,
    pub(super) runtime_name: Option<String>,
    pub(super) wiring: RunnerWiring,
    pub(super) projects: Vec<AdHocProject>,
}

impl AdHocContext {
    pub(super) fn new(
        home: &Home,
        env: &Env,
        admitted: &Admitted,
        considered: &[Considered],
        wiring: &RunnerWiring,
    ) -> Self {
        let runtime_name = admitted
            .global()
            .runner_runtime()
            .ok()
            .map(|runtime| runtime.name().to_owned());
        let projects = considered
            .iter()
            .map(|item| AdHocProject {
                project: item.project.clone(),
                reclamation: item.reclamation,
                regenerable: item.regenerable.clone(),
            })
            .collect();
        Self {
            home: home.clone(),
            env: env.clone(),
            runtime_name,
            wiring: wiring.clone(),
            projects,
        }
    }

    pub(super) fn run(self, reported: &mut Reported, observations: &mut PassObservations) {
        let mut lock: Option<LockGuard> = None;
        let mut adapter_slot: Option<Result<Arc<dyn RuntimeAdapter>, String>> = None;
        for (idx, candidate) in self.projects.iter().enumerate() {
            let slug = &candidate.project.slug;
            let submissions = match worktree_submission::list_active(&self.home, slug) {
                Ok(subs) => {
                    reported.settled(slug, "ad-hoc worktree submissions");
                    subs
                }
                Err(err) => {
                    reported.owed(slug, "ad-hoc worktree submissions", &err.to_string());
                    observations.mark_incomplete(slug);
                    continue;
                }
            };
            if submissions.is_empty() {
                continue;
            }
            if lock.is_none() {
                match LockGuard::try_acquire(&self.home.worktree_release_lock_file()) {
                    Ok(Some(guard)) => {
                        reported.settled(slug, "worktree release lock");
                        lock = Some(guard);
                    }
                    Ok(None) => {
                        reported.owed(
                            slug,
                            "worktree release lock",
                            "another worktree release pass runs on this computer; retried later",
                        );
                        for remaining in &self.projects[idx..] {
                            observations.mark_incomplete(&remaining.project.slug);
                        }
                        break;
                    }
                    Err(err) => {
                        reported.owed(slug, "worktree release lock", &err.to_string());
                        for remaining in &self.projects[idx..] {
                            observations.mark_incomplete(&remaining.project.slug);
                        }
                        break;
                    }
                }
            }
            let adapter = adapter_slot
                .get_or_insert_with(|| {
                    let name = self
                        .runtime_name
                        .as_deref()
                        .ok_or("runner runtime is not configured")?;
                    self.wiring
                        .runtimes
                        .long_lived(name, &self.env)
                        .map_err(|e| e.to_string())
                })
                .as_ref()
                .map(Arc::as_ref)
                .map_err(String::as_str);
            self.run_project(candidate, &submissions, adapter, reported, observations);
        }
        if let Some(Ok(adapter)) = adapter_slot {
            adapter.shutdown();
        }
    }

    /// Synchronous disk-pressure relief for waiting submitted ad-hoc worktrees:
    /// reuses the same lock, local canonical containment check, waiting
    /// eligibility, staging, and sweep as [`Self::run`], while strictly
    /// skipping merged worktree release, branch removal, remote operations,
    /// submission retirement, and maintenance observations.
    pub(super) fn run_waiting_only(
        self,
        reported: &mut Reported,
        observations: &mut PassObservations,
        budget: &PressureBudget,
        report: &mut PressureReport,
    ) {
        let mut lock: Option<LockGuard> = None;
        let mut adapter_slot: Option<Result<Arc<dyn RuntimeAdapter>, String>> = None;
        for candidate in self
            .projects
            .iter()
            .filter(|project| project.reclamation && !project.regenerable.is_empty())
        {
            if budget.exhausted() {
                report.budget_exhausted = true;
                break;
            }
            let slug = &candidate.project.slug;
            let submissions = match worktree_submission::list_active(&self.home, slug) {
                Ok(subs) => subs,
                Err(err) => {
                    tracing::warn!(
                        event = "disk_pressure_ad_hoc_submissions_unreadable",
                        project = %slug,
                        error = %err
                    );
                    continue;
                }
            };
            if submissions.is_empty() {
                continue;
            }
            if lock.is_none() {
                match LockGuard::try_acquire(&self.home.worktree_release_lock_file()) {
                    Ok(Some(guard)) => lock = Some(guard),
                    Ok(None) => {
                        report.ad_hoc_busy = true;
                        break;
                    }
                    Err(err) => {
                        tracing::warn!(
                            event = "disk_pressure_ad_hoc_lock_failed",
                            project = %slug,
                            error = %err
                        );
                        break;
                    }
                }
            }
            let adapter = adapter_slot
                .get_or_insert_with(|| {
                    let name = self
                        .runtime_name
                        .as_deref()
                        .ok_or("runner runtime is not configured")?;
                    self.wiring
                        .runtimes
                        .long_lived(name, &self.env)
                        .map_err(|e| e.to_string())
                })
                .as_ref()
                .map(Arc::as_ref)
                .map_err(String::as_str);
            let (_, remote_main_tip) = match resolve_remote_main(&candidate.project.root) {
                Ok(pair) => pair,
                Err(cause) => {
                    tracing::warn!(
                        event = "disk_pressure_ad_hoc_main_unreadable",
                        project = %slug,
                        cause = %cause
                    );
                    continue;
                }
            };
            for sub in &submissions {
                if budget.exhausted() {
                    report.budget_exhausted = true;
                    break;
                }
                match git::answers(
                    &candidate.project.root,
                    [
                        "merge-base",
                        "--is-ancestor",
                        sub.head.as_str(),
                        remote_main_tip.as_str(),
                    ],
                ) {
                    Ok(false) => {
                        report.ad_hoc_paths_moved += self.reclaim_waiting(
                            &candidate.project,
                            &candidate.regenerable,
                            sub,
                            WaitingRun {
                                adapter,
                                reported,
                                observations,
                                budget: Some(budget),
                            },
                        );
                    }
                    Ok(true) => {
                        // Merged worktree release stays on the deferred pass.
                    }
                    Err(err) => {
                        tracing::warn!(
                            event = "disk_pressure_ad_hoc_containment_failed",
                            project = %slug,
                            error = %err
                        );
                    }
                }
            }
        }
        if let Some(Ok(adapter)) = adapter_slot {
            adapter.shutdown();
        }
    }

    fn run_project(
        &self,
        candidate: &AdHocProject,
        submissions: &[WorktreeSubmission],
        adapter: Result<&dyn RuntimeAdapter, &str>,
        reported: &mut Reported,
        observations: &mut PassObservations,
    ) {
        let project = &candidate.project;
        let (default_branch, remote_main_tip) = match resolve_remote_main(&project.root) {
            Ok(pair) => {
                reported.settled(&project.slug, "ad-hoc canonical main");
                pair
            }
            Err(cause) => {
                reported.owed(&project.slug, "ad-hoc canonical main", &cause);
                observations.mark_incomplete(&project.slug);
                return;
            }
        };
        for sub in submissions {
            let what = format!("ad-hoc worktree {}", sub.worktree.display());
            match git::answers(
                &project.root,
                [
                    "merge-base",
                    "--is-ancestor",
                    sub.head.as_str(),
                    remote_main_tip.as_str(),
                ],
            ) {
                Err(err) => {
                    reported.owed(
                        &project.slug,
                        &what,
                        &format!("merge containment check failed: {err}"),
                    );
                    observations.mark_incomplete(&project.slug);
                }
                Ok(true) => match self.reclaim_merged(project, &default_branch, sub, adapter) {
                    Ok(()) => reported.settled(&project.slug, &format!("merged {what}")),
                    Err(err) => {
                        reported.owed(&project.slug, &format!("merged {what}"), &err.detail);
                        observations.record_ad_hoc_hold(&project.slug, &what, &err.hold);
                    }
                },
                Ok(false) if candidate.reclamation && !candidate.regenerable.is_empty() => {
                    let _ = self.reclaim_waiting(
                        project,
                        &candidate.regenerable,
                        sub,
                        WaitingRun {
                            adapter,
                            reported,
                            observations,
                            budget: None,
                        },
                    );
                }
                Ok(false) => {}
            }
        }
    }

    fn reclaim_waiting(
        &self,
        project: &ProjectRef,
        regenerable: &[RegenerablePath],
        sub: &WorktreeSubmission,
        run: WaitingRun<'_>,
    ) -> usize {
        let WaitingRun {
            adapter,
            reported,
            observations,
            budget,
        } = run;
        let what = format!("ad-hoc worktree {}", sub.worktree.display());
        let ownership = match self.wiring.todo_ownership.as_deref() {
            Some(o) => o,
            None => {
                observations.mark_incomplete(&project.slug);
                reported.owed(
                    &project.slug,
                    &what,
                    "todo workspace ownership check unavailable",
                );
                return 0;
            }
        };
        match ownership.owns_worktree(&project.slug, &sub.worktree) {
            Ok(true) => {
                reported.settled(&project.slug, &what);
                return 0;
            }
            Ok(false) => {}
            Err(err) => {
                observations.mark_incomplete(&project.slug);
                reported.owed(&project.slug, &what, &err.to_string());
                return 0;
            }
        }
        let wt = match waiting_ready(project, sub, adapter) {
            Ok(Some(wt)) => wt,
            Ok(None) => {
                reported.settled(&project.slug, &what);
                return 0;
            }
            Err(hold) => {
                observations.record_ad_hoc_hold(&project.slug, &what, &hold);
                reported.owed(&project.slug, &what, &hold.to_string());
                return 0;
            }
        };
        let (mut admitted, mut left) = (Vec::new(), Vec::new());
        for entry in regenerable {
            if budget.is_some_and(PressureBudget::exhausted) {
                break;
            }
            match examine(&wt.path, entry) {
                Ok(()) => admitted.push(entry.clone()),
                Err(why) => left.push((entry.clone(), why)),
            }
        }
        let key = worktree_key(&project.slug, &sub.worktree);
        let (mut moved, mut owed) = (Vec::new(), Vec::new());
        for entry in &admitted {
            if budget.is_some_and(PressureBudget::exhausted) {
                break;
            }
            match waiting_ready(project, sub, adapter) {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(hold) => {
                    observations.record_ad_hoc_hold(&project.slug, &what, &hold);
                    owed.push(hold.to_string());
                    break;
                }
            }
            let from = wt.path.join(entry.as_path());
            match fresh_staging_with(&wt.path, WAITING_PREFIX, &key)
                .and_then(|to| fsx::rename(&from, &to).map(|()| to))
            {
                Ok(to) => moved.push((entry.clone(), to)),
                Err(err) => left.push((entry.clone(), Left::NotMoved(err.to_string()))),
            }
        }
        if let Some(parent) = wt.path.parent()
            && let Err(cause) = sweep_waiting_staging(parent, &key, budget)
        {
            observations.mark_incomplete(&project.slug);
            owed.push(cause);
        }
        for (entry, why) in &left {
            observations.record_left(&project.slug, &what, entry, why);
        }
        owed.extend(
            left.iter()
                .filter(|(_, w)| matches!(w, Left::NotMoved(_) | Left::Unanswered(_)))
                .map(|(e, w)| format!("{e}: {w}")),
        );
        if owed.is_empty() {
            reported.settled(&project.slug, &what);
        } else {
            reported.owed(&project.slug, &what, &owed.join("; "));
        }
        let kept: Vec<String> = left
            .iter()
            .filter(|(_, w)| !matches!(w, Left::Absent | Left::NotMoved(_) | Left::Unanswered(_)))
            .map(|(e, w)| format!("{e}: {w}"))
            .collect();
        if kept.is_empty() {
            reported.settled(&project.slug, &super::kept_key(&what));
        } else {
            reported.kept(&project.slug, &what, &kept.join("; "));
        }
        if !moved.is_empty() {
            let paths: Vec<String> = moved.iter().map(|(e, _)| e.to_string()).collect();
            tracing::info!(event = "ad_hoc_worktree_reclaimed", project = %project.slug, worktree = %sub.worktree.display(), paths = %paths.join(", "));
        }
        moved.len()
    }

    fn reclaim_merged(
        &self,
        project: &ProjectRef,
        default_branch: &str,
        sub: &WorktreeSubmission,
        adapter: Result<&dyn RuntimeAdapter, &str>,
    ) -> Result<(), AdHocError> {
        let key = worktree_key(&project.slug, &sub.worktree);
        // Step 1: Staged-output sweep & hold-back.
        if let Some(parent) = sub.worktree.parent() {
            sweep_waiting_staging(parent, &key, None).map_err(AdHocHold::Transient)?;
        }
        let ownership = self.wiring.todo_ownership.as_deref().ok_or_else(|| {
            AdHocHold::Transient("todo workspace ownership check unavailable".into())
        })?;
        // Step 2: Worktree release (gates steps 3-4).
        if !ownership
            .owns_worktree(&project.slug, &sub.worktree)
            .map_err(|e| AdHocHold::Transient(e.to_string()))?
        {
            release_merged_worktree(project, sub, &key, adapter)?;
        }
        // Step 3: Local branch deletion (gates step 4).
        let run_origin = release_local_branch(project, default_branch, sub, ownership)
            .map_err(AdHocHold::Transient)?;
        // Step 4: Remote branch deletion on `origin`.
        if run_origin {
            match git::delete_origin_branch_safe(&project.root, "origin", &sub.branch, &sub.head) {
                OriginBranchOutcome::Removed => {
                    tracing::info!(event = "ad_hoc_origin_branch_released", project = %project.slug, branch = %sub.branch);
                }
                OriginBranchOutcome::AlreadyAbsent | OriginBranchOutcome::Advanced => {}
                OriginBranchOutcome::TransientError(cause) => {
                    return Err(AdHocHold::Transient(cause).into());
                }
            }
        }
        // Step 5: Conditional retirement.
        worktree_submission::retire(&self.home, &project.slug, &sub.worktree, &sub.submission_id)
            .map(|_| ())
            .map_err(|e| AdHocHold::Transient(e.to_string()).into())
    }
}

fn resolve_remote_main(root: &Path) -> Result<(String, instrukt_core::ids::CommitSha), String> {
    let default_branch = git::default_branch(root, "origin")
        .map_err(|err| format!("remote canonical main could not be resolved: {err}"))?;
    let remote_ref = format!("refs/remotes/origin/{default_branch}");
    let tip = git::ref_tip(root, &remote_ref)
        .map_err(|err| format!("{remote_ref} could not be read: {err}"))?
        .ok_or_else(|| format!("{remote_ref} is not present in the local checkout"))?;
    Ok((default_branch, tip))
}

fn classify_activity(result: Result<WorktreeActivity, RuntimeError>) -> Result<(), AdHocHold> {
    match result {
        Ok(WorktreeActivity::Idle) => Ok(()),
        Ok(WorktreeActivity::Active { session, reason }) => Err(AdHocHold::ActiveSession {
            session: session.to_string(),
            reason,
        }),
        Err(RuntimeError::MissingCapability {
            runtime,
            capability,
        }) => Err(AdHocHold::MissingRuntimeCapability {
            runtime,
            capability: capability.to_string(),
        }),
        Err(err) => Err(AdHocHold::Transient(format!(
            "runtime worktree activity unobservable: {err}"
        ))),
    }
}

fn check_activity(
    adapter: Result<&dyn RuntimeAdapter, &str>,
    checkout: &Path,
    worktree: &Path,
    hint: Option<&SessionRef>,
) -> Result<(), AdHocHold> {
    let adapter =
        adapter.map_err(|cause| AdHocHold::Transient(format!("runtime unavailable: {cause}")))?;
    classify_activity(adapter.worktree_activity(checkout, worktree, hint))
}

fn hold_from_kept(kept: WorktreeKept) -> AdHocHold {
    match kept {
        WorktreeKept::Locked(reason) => AdHocHold::Locked(reason),
        WorktreeKept::Uncommitted => AdHocHold::Uncommitted,
    }
}

fn matches_submitted_head(wt: &Worktree, sub_branch: &str, sub_head: &CommitSha) -> bool {
    wt.branch.as_deref() == Some(sub_branch) && wt.head.as_ref() == Some(sub_head)
}

/// Whether the worktree in staging is the submitted one: on the submitted
/// branch, or detached from it when an earlier run left it there, at a commit
/// the submitted head holds.
fn staged_is_submitted(
    staged: &Worktree,
    left_by_earlier_run: bool,
    sub_branch: &str,
    in_submitted_head: impl FnOnce(&CommitSha) -> Result<bool, String>,
) -> Result<bool, String> {
    let on_branch = match staged.branch.as_deref() {
        Some(branch) => branch == sub_branch,
        None => left_by_earlier_run,
    };
    match &staged.head {
        Some(head) if on_branch => in_submitted_head(head),
        _ => Ok(false),
    }
}

fn waiting_worktree_eligible(
    wt: &Worktree,
    sub_branch: &str,
    sub_head: &CommitSha,
    porcelain_status: impl FnOnce() -> Result<String, String>,
) -> Result<bool, String> {
    if !matches_submitted_head(wt, sub_branch, sub_head) {
        return Ok(false);
    }
    Ok(porcelain_status()?.trim().is_empty())
}

#[derive(Debug, PartialEq, Eq)]
enum MergedWorktreeDecision {
    LeaveSettled,
    Hold(AdHocHold),
    Remove,
}

fn classify_merged_worktree(
    wt: &Worktree,
    sub_branch: &str,
    sub_head: &CommitSha,
    kept: impl FnOnce() -> Result<Option<WorktreeKept>, String>,
    activity: impl FnOnce() -> Result<(), AdHocHold>,
) -> Result<MergedWorktreeDecision, AdHocHold> {
    if !matches_submitted_head(wt, sub_branch, sub_head) {
        return Ok(MergedWorktreeDecision::LeaveSettled);
    }
    if let Some(kept) = kept().map_err(AdHocHold::Transient)? {
        return Ok(MergedWorktreeDecision::Hold(hold_from_kept(kept)));
    }
    match activity() {
        Ok(()) => Ok(MergedWorktreeDecision::Remove),
        Err(hold) => Ok(MergedWorktreeDecision::Hold(hold)),
    }
}

fn local_branch_deletable(
    sub_branch: &str,
    default_branch: &str,
    todo_owned: impl FnOnce() -> Result<bool, String>,
    listed: impl FnOnce() -> Result<Vec<Worktree>, String>,
    tip_in_submitted_head: impl FnOnce() -> Result<bool, String>,
) -> Result<bool, String> {
    if sub_branch == default_branch || todo_owned()? {
        return Ok(false);
    }
    if listed()?
        .iter()
        .filter(|w| !w.prunable)
        .any(|w| w.branch.as_deref() == Some(sub_branch))
    {
        return Ok(false);
    }
    tip_in_submitted_head()
}

/// Returns `Ok(Some(wt))` if the waiting worktree is listed, on `sub.branch` at
/// `sub.head`, clean, and idle; `Ok(None)` if absent/moved/switched/dirty; `Err`
/// if active or unobservable (owed).
fn waiting_ready(
    project: &ProjectRef,
    sub: &WorktreeSubmission,
    adapter: Result<&dyn RuntimeAdapter, &str>,
) -> Result<Option<Worktree>, AdHocHold> {
    let expected = git::canonical_path(&sub.worktree);
    let Some(wt) = git::worktrees(&project.root)
        .map_err(|e| AdHocHold::Transient(e.to_string()))?
        .into_iter()
        .skip(1)
        .filter(|w| !w.prunable)
        .find(|w| git::canonical_path(&w.path) == expected)
    else {
        return Ok(None);
    };
    if !waiting_worktree_eligible(&wt, &sub.branch, &sub.head, || {
        git::run(&wt.path, ["status", "--porcelain", "--untracked-files=all"])
            .map_err(|err| format!("working tree status could not be read: {err}"))
    })
    .map_err(AdHocHold::Transient)?
    {
        return Ok(None);
    }
    check_activity(adapter, &project.root, &wt.path, sub.session.as_ref())?;
    Ok(Some(wt))
}

fn release_merged_worktree(
    project: &ProjectRef,
    sub: &WorktreeSubmission,
    key: &str,
    adapter: Result<&dyn RuntimeAdapter, &str>,
) -> Result<(), AdHocError> {
    let listed = git::worktrees(&project.root).map_err(|e| AdHocHold::Transient(e.to_string()))?;
    let expected = git::canonical_path(&sub.worktree);
    if listed
        .first()
        .is_some_and(|p| git::canonical_path(&p.path) == expected)
    {
        return Ok(());
    }
    let staging = git::staging_path(&sub.worktree, MOVE_PREFIX, key).ok_or_else(|| {
        AdHocHold::Transient(format!(
            "{} has no parent directory for staging",
            sub.worktree.display()
        ))
    })?;
    let listed_at = |path: &Path| {
        let expected = git::canonical_path(path);
        listed
            .iter()
            .skip(1)
            .find(|w| !w.prunable && git::canonical_path(&w.path) == expected)
    };
    // The folder an earlier run left in staging goes first. At the submitted
    // head it is the submitted worktree, and one at the recorded path is the
    // conversation's; at an older commit it belonged to an earlier submission.
    if let Some(staged) = listed_at(&staging) {
        remove_merged_worktree(project, sub, &staging, true, adapter)?;
        if staged.head.as_ref() == Some(&sub.head) {
            return Ok(());
        }
    }
    let Some(wt) = listed_at(&sub.worktree) else {
        return Ok(());
    };
    match classify_merged_worktree(
        wt,
        &sub.branch,
        &sub.head,
        || git::worktree_kept(wt).map_err(|e| e.to_string()),
        || check_activity(adapter, &project.root, &wt.path, sub.session.as_ref()),
    )? {
        MergedWorktreeDecision::LeaveSettled => Ok(()),
        MergedWorktreeDecision::Hold(hold) => Err(hold.into()),
        MergedWorktreeDecision::Remove => {
            remove_merged_worktree(project, sub, &staging, false, adapter)
        }
    }
}

/// Moves the submitted worktree aside (unless `already_staged`), checks it
/// again there and removes it, or puts it back.
fn remove_merged_worktree(
    project: &ProjectRef,
    sub: &WorktreeSubmission,
    staging: &Path,
    already_staged: bool,
    adapter: Result<&dyn RuntimeAdapter, &str>,
) -> Result<(), AdHocError> {
    match git::move_aside_and_remove(
        &project.root,
        &sub.worktree,
        staging,
        Some(&sub.branch),
        already_staged,
        |staged| {
            if !staged_is_submitted(staged, already_staged, &sub.branch, |head| {
                in_submitted_head(project, sub, head)
            })
            .map_err(AdHocHold::Transient)?
            {
                return Err(AdHocHold::MovedOffSubmittedHead);
            }
            if let Some(kept) =
                git::worktree_kept(staged).map_err(|e| AdHocHold::Transient(e.to_string()))?
            {
                return Err(hold_from_kept(kept));
            }
            match check_activity(adapter, &project.root, &sub.worktree, sub.session.as_ref()) {
                // It runs in the worktree recreated there, not in this one.
                Err(AdHocHold::ActiveSession { .. }) if recreated(project, sub)? => {}
                checked => checked?,
            }
            check_activity(adapter, &project.root, &staged.path, sub.session.as_ref())
        },
    )
    .map_err(|e| AdHocHold::Transient(e.to_string()))?
    {
        MoveRemoveOutcome::Removed => {
            tracing::info!(event = "ad_hoc_worktree_released", project = %project.slug, worktree = %sub.worktree.display(), branch = %sub.branch);
            Ok(())
        }
        MoveRemoveOutcome::Kept {
            cause,
            restore_note,
        } => {
            let detail = match &restore_note {
                Some(note) => format!("{cause}{note}"),
                None => cause.to_string(),
            };
            let hold = match cause {
                MoveAsideKeep::Recheck(hold) => hold,
                MoveAsideKeep::StagingOccupied(_)
                | MoveAsideKeep::WorktreeListFailed(_)
                | MoveAsideKeep::StagingMissing
                | MoveAsideKeep::BranchNotFreed(_)
                | MoveAsideKeep::CommitChanged
                | MoveAsideKeep::RemoveFailed(_) => AdHocHold::Transient(detail.clone()),
            };
            Err(AdHocError { hold, detail })
        }
    }
}

/// Whether git lists a worktree at the submitted worktree's recorded path, asked
/// while the submitted one is in staging.
fn recreated(project: &ProjectRef, sub: &WorktreeSubmission) -> Result<bool, AdHocHold> {
    let expected = git::canonical_path(&sub.worktree);
    Ok(git::worktrees(&project.root)
        .map_err(|e| AdHocHold::Transient(e.to_string()))?
        .iter()
        .any(|w| !w.prunable && git::canonical_path(&w.path) == expected))
}

fn in_submitted_head(
    project: &ProjectRef,
    sub: &WorktreeSubmission,
    commit: &CommitSha,
) -> Result<bool, String> {
    git::answers(
        &project.root,
        [
            "merge-base",
            "--is-ancestor",
            commit.as_str(),
            sub.head.as_str(),
        ],
    )
    .map_err(|e| e.to_string())
}

/// Returns `Ok(true)` if the local branch was deleted or already absent (so step 4
/// may proceed), `Ok(false)` if kept intentionally (settling branch cleanup).
fn release_local_branch(
    project: &ProjectRef,
    default_branch: &str,
    sub: &WorktreeSubmission,
    ownership: &dyn TodoWorkspaceOwnership,
) -> Result<bool, String> {
    let Some(tip) = git::ref_tip(&project.root, &format!("refs/heads/{}", sub.branch))
        .map_err(|e| e.to_string())?
    else {
        return Ok(true);
    };
    if !local_branch_deletable(
        &sub.branch,
        default_branch,
        || {
            ownership
                .owns_branch(&project.slug, &sub.branch)
                .map_err(|e| e.to_string())
        },
        || git::worktrees(&project.root).map_err(|e| e.to_string()),
        || in_submitted_head(project, sub, &tip),
    )? {
        return Ok(false);
    }
    git::delete_local_branch_cas(&project.root, &sub.branch, &tip)
        .map_err(|err| format!("local branch `{}` could not be deleted: {err}", sub.branch))?;
    tracing::info!(event = "ad_hoc_local_branch_released", project = %project.slug, branch = %sub.branch);
    Ok(true)
}

/// Stable 32-hex-char key derived from `(project, canonical_worktree)`.
pub(super) fn worktree_key(project: &ProjectSlug, worktree: &Path) -> String {
    let mut hasher = sha2::Sha256::new();
    hasher.update(project.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(git::canonical_path(worktree).as_os_str().as_encoded_bytes());
    hex::encode(&hasher.finalize()[..16])
}

fn waiting_staged_key(name: &OsStr) -> Option<&str> {
    staged_key(name, WAITING_PREFIX).filter(|key| {
        key.len() == 32 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn sweep_waiting_staging(
    parent: &Path,
    key: &str,
    budget: Option<&PressureBudget>,
) -> Result<(), String> {
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(format!(
                "cannot read staging directory {}: {err}",
                parent.display()
            ));
        }
    };
    let mut errors = Vec::new();
    for entry in entries {
        if budget.is_some_and(PressureBudget::exhausted) {
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                errors.push(format!("cannot read entry in {}: {err}", parent.display()));
                continue;
            }
        };
        if waiting_staged_key(&entry.file_name()) == Some(key)
            && let Err(err) = delete(&entry.path())
        {
            errors.push(format!("cannot delete {}: {err}", entry.path().display()));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use instrukt_runtime::Capability;

    use super::*;

    fn sha(digit: char) -> Result<CommitSha, Box<dyn std::error::Error>> {
        Ok(CommitSha::parse(&digit.to_string().repeat(40))?)
    }

    fn wt(path: &str, branch: Option<&str>, head: Option<CommitSha>, prunable: bool) -> Worktree {
        Worktree {
            path: PathBuf::from(path),
            head,
            branch: branch.map(str::to_owned),
            locked: None,
            prunable,
        }
    }

    #[test]
    fn waiting_staging_name_parser_matches_only_well_formed_keys() {
        if let Ok(slug) = ProjectSlug::parse("demo") {
            let key = worktree_key(&slug, Path::new("/tmp/wt-demo"));
            assert_eq!(key.len(), 32);
            assert_eq!(
                waiting_staged_key(OsStr::new(&format!("{WAITING_PREFIX}{key}-12-99-0"))),
                Some(key.as_str())
            );
            assert_eq!(
                waiting_staged_key(OsStr::new(&format!("{WAITING_PREFIX}{key}-copy"))),
                None
            );
            assert_eq!(
                waiting_staged_key(OsStr::new(
                    ".instrukt-rg-0123456789abcdef0123456789abcdef-1-2-0"
                )),
                None
            );
        }
    }

    #[test]
    fn waiting_worktree_eligible_accepts_clean_worktree_at_submitted_head()
    -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let matching = wt("/wt", Some("adhoc/a"), Some(head1.clone()), false);
        assert!(waiting_worktree_eligible(
            &matching,
            "adhoc/a",
            &head1,
            || Ok(String::new()),
        )?);
        Ok(())
    }

    #[test]
    fn waiting_worktree_eligible_rejects_dirty_worktree() -> Result<(), Box<dyn std::error::Error>>
    {
        let head1 = sha('1')?;
        let matching = wt("/wt", Some("adhoc/a"), Some(head1.clone()), false);
        assert!(!waiting_worktree_eligible(
            &matching,
            "adhoc/a",
            &head1,
            || Ok("?? dirty.txt\n".into()),
        )?);
        Ok(())
    }

    #[test]
    fn waiting_worktree_eligible_rejects_advanced_head() -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let moved = wt("/wt", Some("adhoc/a"), Some(sha('2')?), false);
        assert!(!waiting_worktree_eligible(
            &moved,
            "adhoc/a",
            &head1,
            || { Ok(String::new()) }
        )?);
        Ok(())
    }

    #[test]
    fn waiting_worktree_eligible_rejects_switched_branch() -> Result<(), Box<dyn std::error::Error>>
    {
        let head1 = sha('1')?;
        let switched = wt("/wt", Some("adhoc/other"), Some(head1.clone()), false);
        assert!(!waiting_worktree_eligible(
            &switched,
            "adhoc/a",
            &head1,
            || Ok(String::new()),
        )?);
        Ok(())
    }

    #[test]
    fn waiting_worktree_eligible_rejects_detached_head() -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let detached = wt("/wt", None, Some(head1.clone()), false);
        assert!(!waiting_worktree_eligible(
            &detached,
            "adhoc/a",
            &head1,
            || Ok(String::new()),
        )?);
        Ok(())
    }

    #[test]
    fn classify_merged_worktree_leaves_settled_when_branch_switched()
    -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let switched = wt("/wt", Some("adhoc/other"), Some(head1.clone()), false);
        assert_eq!(
            classify_merged_worktree(&switched, "adhoc/a", &head1, || Ok(None), || Ok(()))?,
            MergedWorktreeDecision::LeaveSettled
        );
        Ok(())
    }

    #[test]
    fn classify_merged_worktree_leaves_settled_when_head_detached()
    -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let detached = wt("/wt", None, Some(head1.clone()), false);
        assert_eq!(
            classify_merged_worktree(&detached, "adhoc/a", &head1, || Ok(None), || Ok(()))?,
            MergedWorktreeDecision::LeaveSettled
        );
        Ok(())
    }

    #[test]
    fn classify_merged_worktree_leaves_settled_when_head_advanced()
    -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let advanced = wt("/wt", Some("adhoc/a"), Some(sha('2')?), false);
        assert_eq!(
            classify_merged_worktree(&advanced, "adhoc/a", &head1, || Ok(None), || Ok(()))?,
            MergedWorktreeDecision::LeaveSettled
        );
        Ok(())
    }

    #[test]
    fn classify_merged_worktree_holds_uncommitted_worktree()
    -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let matching = wt("/wt", Some("adhoc/a"), Some(head1.clone()), false);
        assert!(matches!(
            classify_merged_worktree(
                &matching,
                "adhoc/a",
                &head1,
                || Ok(Some(WorktreeKept::Uncommitted)),
                || Ok(()),
            )?,
            MergedWorktreeDecision::Hold(_)
        ));
        Ok(())
    }

    #[test]
    fn classify_merged_worktree_holds_locked_worktree() -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let matching = wt("/wt", Some("adhoc/a"), Some(head1.clone()), false);
        assert!(matches!(
            classify_merged_worktree(
                &matching,
                "adhoc/a",
                &head1,
                || Ok(Some(WorktreeKept::Locked("busy".into()))),
                || Ok(()),
            )?,
            MergedWorktreeDecision::Hold(_)
        ));
        Ok(())
    }

    #[test]
    fn classify_merged_worktree_holds_active_runtime_session()
    -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let matching = wt("/wt", Some("adhoc/a"), Some(head1.clone()), false);
        let active = classify_activity(Ok(WorktreeActivity::Active {
            session: SessionRef::parse("t3:run-1")?,
            reason: "running".into(),
        }));
        assert!(matches!(
            classify_merged_worktree(&matching, "adhoc/a", &head1, || Ok(None), || active)?,
            MergedWorktreeDecision::Hold(_)
        ));
        Ok(())
    }

    #[test]
    fn classify_merged_worktree_holds_when_runtime_activity_is_unobservable()
    -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let matching = wt("/wt", Some("adhoc/a"), Some(head1.clone()), false);
        let unobs = classify_activity(Err(RuntimeError::MissingCapability {
            runtime: "t3".into(),
            capability: Capability::WorktreeActivity,
        }));
        assert!(matches!(
            classify_merged_worktree(&matching, "adhoc/a", &head1, || Ok(None), || unobs)?,
            MergedWorktreeDecision::Hold(_)
        ));
        Ok(())
    }

    #[test]
    fn classify_merged_worktree_removes_clean_unlocked_idle_worktree()
    -> Result<(), Box<dyn std::error::Error>> {
        let head1 = sha('1')?;
        let matching = wt("/wt", Some("adhoc/a"), Some(head1.clone()), false);
        assert_eq!(
            classify_merged_worktree(&matching, "adhoc/a", &head1, || Ok(None), || Ok(()))?,
            MergedWorktreeDecision::Remove
        );
        Ok(())
    }

    #[test]
    fn staged_worktree_on_the_submitted_branch_is_the_submitted_one()
    -> Result<(), Box<dyn std::error::Error>> {
        let staged = wt("/staged", Some("adhoc/a"), Some(sha('1')?), false);
        assert!(staged_is_submitted(&staged, false, "adhoc/a", |_| Ok(
            true
        ))?);
        Ok(())
    }

    #[test]
    fn staged_worktree_an_earlier_run_detached_is_the_submitted_one()
    -> Result<(), Box<dyn std::error::Error>> {
        let staged = wt("/staged", None, Some(sha('1')?), false);
        assert!(staged_is_submitted(&staged, true, "adhoc/a", |_| Ok(true))?);
        Ok(())
    }

    #[test]
    fn staged_worktree_its_user_detached_just_before_is_not_the_submitted_one()
    -> Result<(), Box<dyn std::error::Error>> {
        let staged = wt("/staged", None, Some(sha('1')?), false);
        assert!(!staged_is_submitted(&staged, false, "adhoc/a", |_| Ok(
            true
        ))?);
        Ok(())
    }

    #[test]
    fn staged_worktree_on_another_branch_is_not_the_submitted_one()
    -> Result<(), Box<dyn std::error::Error>> {
        let staged = wt("/staged", Some("adhoc/other"), Some(sha('1')?), false);
        assert!(!staged_is_submitted(&staged, true, "adhoc/a", |_| Ok(
            true
        ))?);
        Ok(())
    }

    #[test]
    fn staged_worktree_with_a_commit_beyond_the_submitted_head_is_not_the_submitted_one()
    -> Result<(), Box<dyn std::error::Error>> {
        let staged = wt("/staged", None, Some(sha('2')?), false);
        assert!(!staged_is_submitted(&staged, true, "adhoc/a", |_| Ok(
            false
        ))?);
        Ok(())
    }

    #[test]
    fn local_branch_deletable_accepts_prunable_only_worktree_at_submitted_head()
    -> Result<(), Box<dyn std::error::Error>> {
        let prunable = vec![wt("/wt/gone", Some("adhoc/a"), Some(sha('1')?), true)];
        assert!(local_branch_deletable(
            "adhoc/a",
            "main",
            || Ok(false),
            || Ok(prunable),
            || Ok(true),
        )?);
        Ok(())
    }

    #[test]
    fn local_branch_deletable_preserves_advanced_branch() -> Result<(), Box<dyn std::error::Error>>
    {
        assert!(!local_branch_deletable(
            "adhoc/a",
            "main",
            || Ok(false),
            || Ok(Vec::new()),
            || Ok(false),
        )?);
        Ok(())
    }

    #[test]
    fn local_branch_deletable_preserves_branch_checked_out_in_active_worktree()
    -> Result<(), Box<dyn std::error::Error>> {
        let active_checkout = vec![wt("/wt/other", Some("adhoc/a"), Some(sha('1')?), false)];
        assert!(!local_branch_deletable(
            "adhoc/a",
            "main",
            || Ok(false),
            || Ok(active_checkout),
            || Ok(true),
        )?);
        Ok(())
    }

    #[test]
    fn local_branch_deletable_preserves_default_branch() -> Result<(), Box<dyn std::error::Error>> {
        assert!(!local_branch_deletable(
            "main",
            "main",
            || Ok(false),
            || Ok(Vec::new()),
            || Ok(true),
        )?);
        Ok(())
    }

    #[test]
    fn local_branch_deletable_preserves_todo_owned_branch() -> Result<(), Box<dyn std::error::Error>>
    {
        assert!(!local_branch_deletable(
            "adhoc/a",
            "main",
            || Ok(true),
            || Ok(Vec::new()),
            || Ok(true),
        )?);
        Ok(())
    }
}
