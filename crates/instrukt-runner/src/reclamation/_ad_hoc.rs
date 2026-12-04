//! Waiting and post-merge mechanical reclamation for submitted ad-hoc worktrees
//! (`project/instrukt/spec/feature/runner/worktree-reclamation`).
//! Runs strictly on the deferred path under non-blocking `state/ad-hoc-release.lock`
//! (`ad-hoc-release` -> `writer` lock order, outside `state/runner.lock`).

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use instrukt_core::config::{Env, RegenerablePath};
use instrukt_core::fsx::{self, LockGuard};
use instrukt_core::git::{self, MoveRemoveOutcome, OriginBranchOutcome, Worktree, WorktreeKept};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_runtime::{RuntimeAdapter, RuntimeError, WorktreeActivity};
use sha2::Digest as _;

use crate::interfaces::{ProjectRef, RunnerWiring, TodoWorkspaceOwnership};
use crate::worktree_submission::{self, WorktreeSubmission};

use super::{Left, Reported, delete, examine, fresh_staging_with, staged_key};

const WAITING_PREFIX: &str = ".instrukt-arg-";
const MOVE_PREFIX: &str = ".instrukt-ar-";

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
    pub(super) fn run(self, reported: &mut Reported) {
        let mut lock: Option<LockGuard> = None;
        let mut adapter_slot: Option<Result<Arc<dyn RuntimeAdapter>, String>> = None;
        for candidate in &self.projects {
            let slug = &candidate.project.slug;
            let submissions = match worktree_submission::list_active(&self.home, slug) {
                Ok(subs) => {
                    reported.settled(slug, "ad-hoc worktree submissions");
                    subs
                }
                Err(err) => {
                    reported.owed(slug, "ad-hoc worktree submissions", &err.to_string());
                    continue;
                }
            };
            if submissions.is_empty() {
                continue;
            }
            if lock.is_none() {
                match LockGuard::try_acquire(&self.home.ad_hoc_release_lock_file()) {
                    Ok(Some(guard)) => {
                        reported.settled(slug, "ad-hoc release lock");
                        lock = Some(guard);
                    }
                    Ok(None) => {
                        reported.owed(
                            slug,
                            "ad-hoc release lock",
                            "another ad-hoc reclamation pass runs on this computer; retried later",
                        );
                        break;
                    }
                    Err(err) => {
                        reported.owed(slug, "ad-hoc release lock", &err.to_string());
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
            self.run_project(candidate, &submissions, adapter, reported);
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
    ) {
        let project = &candidate.project;
        let (default_branch, remote_main_tip) = match resolve_remote_main(&project.root) {
            Ok(pair) => {
                reported.settled(&project.slug, "ad-hoc canonical main");
                pair
            }
            Err(cause) => {
                reported.owed(&project.slug, "ad-hoc canonical main", &cause);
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
                Err(err) => reported.owed(
                    &project.slug,
                    &what,
                    &format!("merge containment check failed: {err}"),
                ),
                Ok(true) => match self.reclaim_merged(project, &default_branch, sub, adapter) {
                    Ok(()) => reported.settled(&project.slug, &format!("merged {what}")),
                    Err(cause) => reported.owed(&project.slug, &format!("merged {what}"), &cause),
                },
                Ok(false) if candidate.reclamation && !candidate.regenerable.is_empty() => {
                    self.reclaim_waiting(project, &candidate.regenerable, sub, adapter, reported);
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
        adapter: Result<&dyn RuntimeAdapter, &str>,
        reported: &mut Reported,
    ) {
        let what = format!("ad-hoc worktree {}", sub.worktree.display());
        let ownership = match self.wiring.todo_ownership.as_deref() {
            Some(o) => o,
            None => {
                return reported.owed(
                    &project.slug,
                    &what,
                    "todo workspace ownership check unavailable",
                );
            }
        };
        match ownership.owns_worktree(&project.slug, &sub.worktree) {
            Ok(true) => return reported.settled(&project.slug, &what),
            Ok(false) => {}
            Err(err) => return reported.owed(&project.slug, &what, &err.to_string()),
        }
        let wt = match waiting_ready(project, sub, adapter) {
            Ok(Some(wt)) => wt,
            Ok(None) => return reported.settled(&project.slug, &what),
            Err(cause) => return reported.owed(&project.slug, &what, &cause),
        };
        let (mut admitted, mut left) = (Vec::new(), Vec::new());
        for entry in regenerable {
            match examine(&wt.path, entry) {
                Ok(()) => admitted.push(entry.clone()),
                Err(why) => left.push((entry.clone(), why)),
            }
        }
        let key = worktree_key(&project.slug, &sub.worktree);
        let (mut moved, mut owed) = (Vec::new(), Vec::new());
        for entry in &admitted {
            match waiting_ready(project, sub, adapter) {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(cause) => {
                    owed.push(cause);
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
            && let Err(cause) = sweep_waiting_staging(parent, &key)
        {
            owed.push(cause);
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
    }

    fn reclaim_merged(
        &self,
        project: &ProjectRef,
        default_branch: &str,
        sub: &WorktreeSubmission,
        adapter: Result<&dyn RuntimeAdapter, &str>,
    ) -> Result<(), String> {
        let key = worktree_key(&project.slug, &sub.worktree);
        // Step 1: Staged-output sweep & hold-back.
        if let Some(parent) = sub.worktree.parent() {
            sweep_waiting_staging(parent, &key)?;
        }
        let ownership = self
            .wiring
            .todo_ownership
            .as_deref()
            .ok_or("todo workspace ownership check unavailable")?;
        // Step 2: Worktree release (gates steps 3-4).
        if !ownership
            .owns_worktree(&project.slug, &sub.worktree)
            .map_err(|e| e.to_string())?
        {
            release_merged_worktree(project, sub, &key, adapter)?;
        }
        // Step 3: Local branch deletion (gates step 4).
        let run_origin = release_local_branch(project, default_branch, sub, ownership)?;
        // Step 4: Remote branch deletion on `origin`.
        if run_origin {
            match git::delete_origin_branch_safe(&project.root, "origin", &sub.branch, &sub.head) {
                OriginBranchOutcome::Removed => {
                    tracing::info!(event = "ad_hoc_origin_branch_released", project = %project.slug, branch = %sub.branch);
                }
                OriginBranchOutcome::AlreadyAbsent | OriginBranchOutcome::Advanced => {}
                OriginBranchOutcome::TransientError(cause) => return Err(cause),
            }
        }
        // Step 5: Conditional retirement.
        worktree_submission::retire(&self.home, &project.slug, &sub.worktree, &sub.submission_id)
            .map(|_| ())
            .map_err(|e| e.to_string())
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

fn classify_activity(result: Result<WorktreeActivity, RuntimeError>) -> Result<(), String> {
    match result {
        Ok(WorktreeActivity::Idle) => Ok(()),
        Ok(WorktreeActivity::Active { session, reason }) => {
            Err(format!("active session {session} ({reason})"))
        }
        Err(RuntimeError::MissingCapability {
            runtime,
            capability,
        }) => Err(format!(
            "runtime `{runtime}` lacks required `{capability}` capability"
        )),
        Err(err) => Err(format!("runtime worktree activity unobservable: {err}")),
    }
}

fn check_activity(
    adapter: Result<&dyn RuntimeAdapter, &str>,
    checkout: &Path,
    worktree: &Path,
    hint: Option<&SessionRef>,
) -> Result<(), String> {
    let adapter = adapter.map_err(|cause| format!("runtime unavailable: {cause}"))?;
    classify_activity(adapter.worktree_activity(checkout, worktree, hint))
}

fn format_kept(kept: WorktreeKept) -> String {
    match kept {
        WorktreeKept::Locked(reason) if reason.is_empty() => "worktree is locked".into(),
        WorktreeKept::Locked(reason) => format!("worktree is locked ({reason})"),
        WorktreeKept::Uncommitted => "worktree holds uncommitted changes".into(),
    }
}

fn matches_submitted_head(wt: &Worktree, sub_branch: &str, sub_head: &CommitSha) -> bool {
    wt.branch.as_deref() == Some(sub_branch) && wt.head.as_ref() == Some(sub_head)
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
    Hold(String),
    Remove,
}

fn classify_merged_worktree(
    wt: &Worktree,
    sub_branch: &str,
    sub_head: &CommitSha,
    kept: impl FnOnce() -> Result<Option<WorktreeKept>, String>,
    activity: impl FnOnce() -> Result<(), String>,
) -> Result<MergedWorktreeDecision, String> {
    if !matches_submitted_head(wt, sub_branch, sub_head) {
        return Ok(MergedWorktreeDecision::LeaveSettled);
    }
    if let Some(kept) = kept()? {
        return Ok(MergedWorktreeDecision::Hold(format_kept(kept)));
    }
    match activity() {
        Ok(()) => Ok(MergedWorktreeDecision::Remove),
        Err(cause) => Ok(MergedWorktreeDecision::Hold(cause)),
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
) -> Result<Option<Worktree>, String> {
    let expected = git::canonical_path(&sub.worktree);
    let Some(wt) = git::worktrees(&project.root)
        .map_err(|e| e.to_string())?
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
    })? {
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
) -> Result<(), String> {
    let listed = git::worktrees(&project.root).map_err(|e| e.to_string())?;
    let expected = git::canonical_path(&sub.worktree);
    if listed
        .first()
        .is_some_and(|p| git::canonical_path(&p.path) == expected)
    {
        return Ok(());
    }
    let staging = git::staging_path(&sub.worktree, MOVE_PREFIX, key).ok_or_else(|| {
        format!(
            "{} has no parent directory for staging",
            sub.worktree.display()
        )
    })?;
    let expected_staging = git::canonical_path(&staging);
    let Some((wt, already_staged)) =
        listed
            .into_iter()
            .skip(1)
            .filter(|w| !w.prunable)
            .find_map(|w| {
                let p = git::canonical_path(&w.path);
                if p == expected {
                    Some((w, false))
                } else if p == expected_staging {
                    Some((w, true))
                } else {
                    None
                }
            })
    else {
        return Ok(());
    };
    match classify_merged_worktree(
        &wt,
        &sub.branch,
        &sub.head,
        || git::worktree_kept(&wt).map_err(|e| e.to_string()),
        || {
            check_activity(adapter, &project.root, &wt.path, sub.session.as_ref())?;
            if already_staged {
                check_activity(adapter, &project.root, &sub.worktree, sub.session.as_ref())?;
            }
            Ok(())
        },
    )? {
        MergedWorktreeDecision::LeaveSettled => return Ok(()),
        MergedWorktreeDecision::Hold(cause) => return Err(cause),
        MergedWorktreeDecision::Remove => {}
    }
    match git::move_aside_and_remove(
        &project.root,
        &sub.worktree,
        &staging,
        already_staged,
        |staged| {
            if !matches_submitted_head(staged, &sub.branch, &sub.head) {
                return Err("worktree moved off submitted branch or head during move-aside".into());
            }
            if let Some(kept) = git::worktree_kept(staged).map_err(|e| e.to_string())? {
                return Err(format_kept(kept));
            }
            check_activity(adapter, &project.root, &sub.worktree, sub.session.as_ref())?;
            check_activity(adapter, &project.root, &staged.path, sub.session.as_ref())
        },
    )
    .map_err(|e| e.to_string())?
    {
        MoveRemoveOutcome::Removed => {
            tracing::info!(event = "ad_hoc_worktree_released", project = %project.slug, worktree = %sub.worktree.display(), branch = %sub.branch);
            Ok(())
        }
        MoveRemoveOutcome::Kept(cause) => Err(cause),
    }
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
        || {
            git::answers(
                &project.root,
                [
                    "merge-base",
                    "--is-ancestor",
                    tip.as_str(),
                    sub.head.as_str(),
                ],
            )
            .map_err(|e| e.to_string())
        },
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

fn sweep_waiting_staging(parent: &Path, key: &str) -> Result<(), String> {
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
