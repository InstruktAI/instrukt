//! Waiting and post-merge mechanical reclamation for submitted ad-hoc worktrees
//! (`project/instrukt/spec/feature/runner/worktree-reclamation`,
//! `project/instrukt/spec/feature/runner/worktree-submission`).
//!
//! Runs strictly on the deferred reclamation path holding neither `state/runner.lock`
//! nor `state/writer.lock`; serializes with other ad-hoc reclamation passes via a
//! non-blocking `state/ad-hoc-release.lock` (`ad-hoc-release` -> `writer` lock order).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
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

use super::{Left, Reported, delete, examine};

const WAITING_STAGING_PREFIX: &str = ".instrukt-arg-";
const MOVE_ASIDE_PREFIX: &str = ".instrukt-ar-";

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
        if self.projects.is_empty() {
            return;
        }
        let mut lock: Option<LockGuard> = None;
        let mut adapter_slot: Option<Result<Arc<dyn RuntimeAdapter>, String>> = None;

        for candidate in &self.projects {
            let slug = &candidate.project.slug;
            let submissions = match worktree_submission::list_active(&self.home, slug) {
                Ok(submissions) => {
                    reported.settled(slug, "ad-hoc worktree submissions");
                    submissions
                }
                Err(error) => {
                    reported.owed(slug, "ad-hoc worktree submissions", &error.to_string());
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
                            "another ad-hoc reclamation pass runs on this computer; it is retried on a later invocation",
                        );
                        break;
                    }
                    Err(error) => {
                        reported.owed(slug, "ad-hoc release lock", &error.to_string());
                        break;
                    }
                }
            }

            let adapter_result = adapter_slot.get_or_insert_with(|| self.resolve_adapter());
            let adapter = adapter_result
                .as_ref()
                .map(|shared| shared.as_ref())
                .map_err(String::as_str);

            self.run_project(candidate, &submissions, adapter, reported);
        }

        if let Some(Ok(adapter)) = adapter_slot {
            adapter.shutdown();
        }
    }

    fn resolve_adapter(&self) -> Result<Arc<dyn RuntimeAdapter>, String> {
        let Some(name) = self.runtime_name.as_deref() else {
            return Err("runner runtime is not configured".into());
        };
        self.wiring
            .runtimes
            .long_lived(name, &self.env)
            .map_err(|error| error.to_string())
    }

    fn run_project(
        &self,
        candidate: &AdHocProject,
        submissions: &[WorktreeSubmission],
        adapter: Result<&dyn RuntimeAdapter, &str>,
        reported: &mut Reported,
    ) {
        let project = &candidate.project;
        let default_branch = match git::default_branch(&project.root, "origin") {
            Ok(branch) => branch,
            Err(error) => {
                reported.owed(
                    &project.slug,
                    "ad-hoc canonical main",
                    &format!("remote canonical main could not be resolved: {error}"),
                );
                return;
            }
        };
        let remote_main_ref = format!("refs/remotes/origin/{default_branch}");
        let remote_main_tip = match git::ref_tip(&project.root, &remote_main_ref) {
            Ok(Some(tip)) => {
                reported.settled(&project.slug, "ad-hoc canonical main");
                tip
            }
            Ok(None) => {
                reported.owed(
                    &project.slug,
                    "ad-hoc canonical main",
                    &format!("{remote_main_ref} is not present in the local checkout"),
                );
                return;
            }
            Err(error) => {
                reported.owed(
                    &project.slug,
                    "ad-hoc canonical main",
                    &format!("{remote_main_ref} could not be read: {error}"),
                );
                return;
            }
        };

        for sub in submissions {
            let what = format!("ad-hoc worktree {}", sub.worktree.display());
            let contained = match git::answers(
                &project.root,
                [
                    "merge-base",
                    "--is-ancestor",
                    sub.head.as_str(),
                    remote_main_tip.as_str(),
                ],
            ) {
                Ok(contained) => contained,
                Err(error) => {
                    reported.owed(
                        &project.slug,
                        &what,
                        &format!("cannot check merge containment in {remote_main_ref}: {error}"),
                    );
                    continue;
                }
            };

            if contained {
                self.reclaim_merged(project, &default_branch, sub, adapter, reported);
            } else if candidate.reclamation && !candidate.regenerable.is_empty() {
                self.reclaim_waiting(project, &candidate.regenerable, sub, adapter, reported);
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
        let Some(ownership) = self.ownership_or_owed(project, &what, reported) else {
            return;
        };
        match ownership.owns_worktree(&project.slug, &sub.worktree) {
            Ok(true) => {
                reported.settled(&project.slug, &what);
                return;
            }
            Ok(false) => {}
            Err(error) => {
                reported.owed(&project.slug, &what, &error.to_string());
                return;
            }
        }

        let Some(wt) = find_waiting_worktree(project, sub, &what, reported) else {
            return;
        };
        if let Err(cause) = verify_clean_and_idle(project, &wt, sub, adapter) {
            if cause.owed {
                reported.owed(&project.slug, &what, &cause.detail);
            } else {
                reported.settled(&project.slug, &what);
            }
            return;
        }

        let mut admitted = Vec::new();
        let mut left = Vec::new();
        for entry in regenerable {
            match examine(&wt.path, entry) {
                Ok(()) => admitted.push(entry.clone()),
                Err(why) => left.push((entry.clone(), why)),
            }
        }

        let key = worktree_key(&project.slug, &sub.worktree);
        let mut moved = Vec::new();
        let mut owed = Vec::new();
        for entry in &admitted {
            if let Err(cause) = recheck_waiting_before_rename(project, sub, adapter) {
                if cause.owed {
                    owed.push(cause.detail);
                }
                break;
            }
            let from = wt.path.join(entry.as_path());
            match fresh_waiting_staging(&wt.path, &key)
                .and_then(|to| fsx::rename(&from, &to).map(|()| to))
            {
                Ok(to) => moved.push((entry.clone(), to)),
                Err(error) => left.push((entry.clone(), Left::NotMoved(error.to_string()))),
            }
        }

        if let Some(parent) = wt.path.parent()
            && let Err(cause) = sweep_waiting_staging(parent, &key)
        {
            owed.push(cause);
        }

        owed.extend(
            left.iter()
                .filter(|(_, why)| matches!(why, Left::NotMoved(_) | Left::Unanswered(_)))
                .map(|(entry, why)| format!("{entry}: {why}")),
        );
        if owed.is_empty() {
            reported.settled(&project.slug, &what);
        } else {
            reported.owed(&project.slug, &what, &owed.join("; "));
        }
        let kept: Vec<String> = left
            .iter()
            .filter(|(_, why)| {
                !matches!(why, Left::Absent | Left::NotMoved(_) | Left::Unanswered(_))
            })
            .map(|(entry, why)| format!("{entry}: {why}"))
            .collect();
        if kept.is_empty() {
            reported.settled(&project.slug, &super::kept_key(&what));
        } else {
            reported.kept(&project.slug, &what, &kept.join("; "));
        }
        if !moved.is_empty() {
            let paths: Vec<String> = moved.iter().map(|(entry, _)| entry.to_string()).collect();
            tracing::info!(
                event = "ad_hoc_worktree_reclaimed",
                project = %project.slug,
                worktree = %sub.worktree.display(),
                paths = %paths.join(", ")
            );
        }
    }

    fn reclaim_merged(
        &self,
        project: &ProjectRef,
        default_branch: &str,
        sub: &WorktreeSubmission,
        adapter: Result<&dyn RuntimeAdapter, &str>,
        reported: &mut Reported,
    ) {
        let what = format!("merged ad-hoc worktree {}", sub.worktree.display());
        let key = worktree_key(&project.slug, &sub.worktree);

        // Step 1: Staged-output sweep & hold-back.
        if let Some(parent) = sub.worktree.parent()
            && let Err(cause) = sweep_waiting_staging(parent, &key)
        {
            reported.owed(&project.slug, &what, &cause);
            return;
        }

        let Some(ownership) = self.ownership_or_owed(project, &what, reported) else {
            return;
        };

        // Step 2: Worktree release (gates steps 3-4).
        let todo_owns_worktree = match ownership.owns_worktree(&project.slug, &sub.worktree) {
            Ok(owned) => owned,
            Err(error) => {
                reported.owed(&project.slug, &what, &error.to_string());
                return;
            }
        };
        if !todo_owns_worktree
            && let Err(cause) = release_merged_worktree(project, sub, &key, adapter)
        {
            reported.owed(&project.slug, &what, &cause);
            return;
        }

        // Step 3: Local branch deletion (gates step 4).
        let run_origin_step = match release_local_branch(project, default_branch, sub, ownership) {
            Ok(LocalBranchOutcome::DeletedOrAbsent) => true,
            Ok(LocalBranchOutcome::KeptSettled) => false,
            Err(cause) => {
                reported.owed(&project.slug, &what, &cause);
                return;
            }
        };

        // Step 4: Remote branch deletion on `origin`.
        if run_origin_step {
            match git::delete_origin_branch_safe(&project.root, "origin", &sub.branch, &sub.head) {
                OriginBranchOutcome::Removed => {
                    tracing::info!(
                        event = "ad_hoc_origin_branch_released",
                        project = %project.slug,
                        branch = %sub.branch
                    );
                }
                OriginBranchOutcome::AlreadyAbsent | OriginBranchOutcome::Advanced => {}
                OriginBranchOutcome::TransientError(cause) => {
                    reported.owed(&project.slug, &what, &cause);
                    return;
                }
            }
        }

        // Step 5: Conditional retirement (only once steps 1-4 leave nothing owed).
        match worktree_submission::retire(
            &self.home,
            &project.slug,
            &sub.worktree,
            &sub.submission_id,
        ) {
            Ok(_) => reported.settled(&project.slug, &what),
            Err(error) => reported.owed(&project.slug, &what, &error.to_string()),
        }
    }

    fn ownership_or_owed(
        &self,
        project: &ProjectRef,
        what: &str,
        reported: &mut Reported,
    ) -> Option<&dyn TodoWorkspaceOwnership> {
        match self.wiring.todo_ownership.as_deref() {
            Some(ownership) => Some(ownership),
            None => {
                reported.owed(
                    &project.slug,
                    what,
                    "todo workspace ownership check is unavailable",
                );
                None
            }
        }
    }
}

struct GuardFailure {
    owed: bool,
    detail: String,
}

fn check_activity(
    adapter: Result<&dyn RuntimeAdapter, &str>,
    checkout: &Path,
    worktree: &Path,
    hint: Option<&SessionRef>,
) -> Result<(), String> {
    let adapter = adapter.map_err(|cause| format!("runtime unavailable: {cause}"))?;
    match adapter.worktree_activity(checkout, worktree, hint) {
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
        Err(error) => Err(format!("runtime worktree activity unobservable: {error}")),
    }
}

fn find_waiting_worktree(
    project: &ProjectRef,
    sub: &WorktreeSubmission,
    what: &str,
    reported: &mut Reported,
) -> Option<Worktree> {
    let listed = match git::worktrees(&project.root) {
        Ok(listed) => listed,
        Err(error) => {
            reported.owed(&project.slug, what, &error.to_string());
            return None;
        }
    };
    let expected = git::canonical_path(&sub.worktree);
    let found = listed
        .into_iter()
        .skip(1)
        .filter(|wt| !wt.prunable)
        .find(|wt| git::canonical_path(&wt.path) == expected);
    let Some(wt) = found else {
        reported.settled(&project.slug, what);
        return None;
    };
    if wt.branch.as_deref() != Some(sub.branch.as_str()) || wt.head.as_ref() != Some(&sub.head) {
        reported.settled(&project.slug, what);
        return None;
    }
    Some(wt)
}

fn verify_clean_and_idle(
    project: &ProjectRef,
    wt: &Worktree,
    sub: &WorktreeSubmission,
    adapter: Result<&dyn RuntimeAdapter, &str>,
) -> Result<(), GuardFailure> {
    let changes = git::run(&wt.path, ["status", "--porcelain", "--untracked-files=all"]).map_err(
        |error| GuardFailure {
            owed: true,
            detail: format!("working tree status could not be read: {error}"),
        },
    )?;
    if !changes.trim().is_empty() {
        return Err(GuardFailure {
            owed: false,
            detail: "working tree holds uncommitted changes".into(),
        });
    }
    check_activity(adapter, &project.root, &wt.path, sub.session.as_ref())
        .map_err(|detail| GuardFailure { owed: true, detail })
}

fn recheck_waiting_before_rename(
    project: &ProjectRef,
    sub: &WorktreeSubmission,
    adapter: Result<&dyn RuntimeAdapter, &str>,
) -> Result<(), GuardFailure> {
    let listed = git::worktrees(&project.root).map_err(|error| GuardFailure {
        owed: true,
        detail: error.to_string(),
    })?;
    let expected = git::canonical_path(&sub.worktree);
    let wt = listed
        .into_iter()
        .skip(1)
        .filter(|wt| !wt.prunable)
        .find(|wt| git::canonical_path(&wt.path) == expected)
        .ok_or_else(|| GuardFailure {
            owed: false,
            detail: "worktree is no longer listed".into(),
        })?;
    if wt.branch.as_deref() != Some(sub.branch.as_str()) || wt.head.as_ref() != Some(&sub.head) {
        return Err(GuardFailure {
            owed: false,
            detail: "worktree moved off submitted branch or head".into(),
        });
    }
    verify_clean_and_idle(project, &wt, sub, adapter)
}

fn release_merged_worktree(
    project: &ProjectRef,
    sub: &WorktreeSubmission,
    key: &str,
    adapter: Result<&dyn RuntimeAdapter, &str>,
) -> Result<(), String> {
    let listed = git::worktrees(&project.root).map_err(|error| error.to_string())?;
    let expected = git::canonical_path(&sub.worktree);
    if listed
        .first()
        .is_some_and(|primary| git::canonical_path(&primary.path) == expected)
    {
        return Ok(());
    }
    let staging = git::staging_path(&sub.worktree, MOVE_ASIDE_PREFIX, key).ok_or_else(|| {
        format!(
            "{} has no parent directory for move-aside staging",
            sub.worktree.display()
        )
    })?;
    let expected_staging = git::canonical_path(&staging);

    let located = listed
        .into_iter()
        .skip(1)
        .filter(|wt| !wt.prunable)
        .find_map(|wt| {
            let path = git::canonical_path(&wt.path);
            if path == expected {
                Some((wt, false))
            } else if path == expected_staging {
                Some((wt, true))
            } else {
                None
            }
        });
    let Some((wt, already_staged)) = located else {
        return Ok(());
    };

    if wt.branch.as_deref() != Some(sub.branch.as_str()) || wt.head.as_ref() != Some(&sub.head) {
        return Ok(());
    }

    match git::worktree_kept(&wt).map_err(|error| error.to_string())? {
        Some(WorktreeKept::Locked(reason)) if reason.is_empty() => {
            return Err("worktree is locked".into());
        }
        Some(WorktreeKept::Locked(reason)) => {
            return Err(format!("worktree is locked ({reason})"));
        }
        Some(WorktreeKept::Uncommitted) => {
            return Err("worktree holds uncommitted changes".into());
        }
        None => {}
    }

    check_activity(adapter, &project.root, &wt.path, sub.session.as_ref())?;
    if already_staged {
        check_activity(adapter, &project.root, &sub.worktree, sub.session.as_ref())?;
    }

    let outcome = git::move_aside_and_remove(
        &project.root,
        &sub.worktree,
        &staging,
        already_staged,
        |staged| {
            if staged.branch.as_deref() != Some(sub.branch.as_str())
                || staged.head.as_ref() != Some(&sub.head)
            {
                return Err("worktree moved off submitted branch or head during move-aside".into());
            }
            match git::worktree_kept(staged).map_err(|error| error.to_string())? {
                Some(WorktreeKept::Locked(reason)) if reason.is_empty() => {
                    return Err("worktree became locked".into());
                }
                Some(WorktreeKept::Locked(reason)) => {
                    return Err(format!("worktree became locked ({reason})"));
                }
                Some(WorktreeKept::Uncommitted) => {
                    return Err("worktree gained uncommitted changes".into());
                }
                None => {}
            }
            check_activity(adapter, &project.root, &sub.worktree, sub.session.as_ref())?;
            check_activity(adapter, &project.root, &staged.path, sub.session.as_ref())?;
            Ok(())
        },
    )
    .map_err(|error| error.to_string())?;

    match outcome {
        MoveRemoveOutcome::Removed => {
            tracing::info!(
                event = "ad_hoc_worktree_released",
                project = %project.slug,
                worktree = %sub.worktree.display(),
                branch = %sub.branch
            );
            Ok(())
        }
        MoveRemoveOutcome::Kept(cause) => Err(cause),
    }
}

enum LocalBranchOutcome {
    DeletedOrAbsent,
    KeptSettled,
}

fn release_local_branch(
    project: &ProjectRef,
    default_branch: &str,
    sub: &WorktreeSubmission,
    ownership: &dyn TodoWorkspaceOwnership,
) -> Result<LocalBranchOutcome, String> {
    let reference = format!("refs/heads/{}", sub.branch);
    let Some(tip) = git::ref_tip(&project.root, &reference).map_err(|error| error.to_string())?
    else {
        return Ok(LocalBranchOutcome::DeletedOrAbsent);
    };

    if sub.branch == default_branch {
        return Ok(LocalBranchOutcome::KeptSettled);
    }

    if ownership
        .owns_branch(&project.slug, &sub.branch)
        .map_err(|error| error.to_string())?
    {
        return Ok(LocalBranchOutcome::KeptSettled);
    }

    let listed = git::worktrees(&project.root).map_err(|error| error.to_string())?;
    if listed
        .iter()
        .filter(|wt| !wt.prunable)
        .any(|wt| wt.branch.as_deref() == Some(sub.branch.as_str()))
    {
        return Ok(LocalBranchOutcome::KeptSettled);
    }

    let eligible = branch_contained_in_head(&project.root, &tip, &sub.head)?;
    if !eligible {
        return Ok(LocalBranchOutcome::KeptSettled);
    }

    git::delete_local_branch_cas(&project.root, &sub.branch, &tip).map_err(|error| {
        format!(
            "local branch `{}` could not be deleted: {error}",
            sub.branch
        )
    })?;
    tracing::info!(
        event = "ad_hoc_local_branch_released",
        project = %project.slug,
        branch = %sub.branch
    );
    Ok(LocalBranchOutcome::DeletedOrAbsent)
}

fn branch_contained_in_head(
    root: &Path,
    tip: &CommitSha,
    submitted_head: &CommitSha,
) -> Result<bool, String> {
    git::answers(
        root,
        [
            "merge-base",
            "--is-ancestor",
            tip.as_str(),
            submitted_head.as_str(),
        ],
    )
    .map_err(|error| error.to_string())
}

/// Stable 32-hex-char key derived from `(project, canonical_worktree)` so
/// staging artifacts survive submission supersession without keying on
/// `submission_id`.
pub(super) fn worktree_key(project: &ProjectSlug, worktree: &Path) -> String {
    let mut hasher = sha2::Sha256::new();
    hasher.update(project.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(git::canonical_path(worktree).as_os_str().as_encoded_bytes());
    hex::encode(&hasher.finalize()[..16])
}

fn fresh_waiting_staging(worktree: &Path, key: &str) -> std::io::Result<PathBuf> {
    let parent = worktree.parent().ok_or_else(|| {
        std::io::Error::other(format!("{} has no directory beside it", worktree.display()))
    })?;
    let moment = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    for attempt in 0u32.. {
        let candidate = parent.join(format!(
            "{WAITING_STAGING_PREFIX}{key}-{}-{moment}-{attempt}",
            std::process::id()
        ));
        match std::fs::symlink_metadata(&candidate) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
            Err(error) => return Err(error),
            Ok(_) => {}
        }
    }
    Err(std::io::Error::other("no fresh ad-hoc staging name"))
}

fn waiting_staged_key(name: &OsStr) -> Option<&str> {
    let rest = name.to_str()?.strip_prefix(WAITING_STAGING_PREFIX)?;
    let mut parts = rest.split('-');
    let key = parts.next()?;
    if key.len() != 32 || !key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let suffix: Vec<&str> = parts.collect();
    let decimal = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    (suffix.len() == 3 && suffix.iter().all(decimal)).then_some(key)
}

fn sweep_waiting_staging(parent: &Path, key: &str) -> Result<(), String> {
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "cannot read staging directory {}: {error}",
                parent.display()
            ));
        }
    };
    let mut errors = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(format!(
                    "cannot read entry in {}: {error}",
                    parent.display()
                ));
                continue;
            }
        };
        if waiting_staged_key(&entry.file_name()) != Some(key) {
            continue;
        }
        let path = entry.path();
        if let Err(error) = delete(&path) {
            errors.push(format!("cannot delete {}: {error}", path.display()));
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
    use super::*;

    #[test]
    fn waiting_staging_name_parser_matches_only_well_formed_keys() {
        let slug = ProjectSlug::parse("demo");
        assert!(slug.is_ok());
        if let Ok(slug) = slug {
            let key = worktree_key(&slug, Path::new("/tmp/wt-demo"));
            assert_eq!(key.len(), 32);
            let valid = format!("{WAITING_STAGING_PREFIX}{key}-1234-999999-0");
            assert_eq!(waiting_staged_key(OsStr::new(&valid)), Some(key.as_str()));
            assert_eq!(
                waiting_staged_key(OsStr::new(&format!("{WAITING_STAGING_PREFIX}{key}-copy"))),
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
}
