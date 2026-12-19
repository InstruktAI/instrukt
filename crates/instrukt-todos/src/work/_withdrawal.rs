//! Intent-free release of a withdrawn todo's working resources — its linked
//! worktrees, empty task workspace, and local work branch — outside
//! `state/writer.lock` and under the unified `state/worktree-release.lock`
//! (`project/instrukt/spec/feature/work/todos`, "Parking, withdrawal and
//! delivery"; `sdlc/policy/state-storage`).
//!
//! No `withdrawal_intents` table or marker ref is written: git itself is the
//! source of truth, reusing `instrukt_core::git::move_aside_and_remove` (the
//! same intent-free sequence delivered reclamation uses) and compare-and-delete
//! branch removal against the exact recovery commit SHA durably recorded in
//! `TodoRecord::withdraw` before the branch is deleted.

use std::path::{Path, PathBuf};
use std::time::Duration;

use instrukt_core::git::{self, MoveAsideKeep, MoveRemoveOutcome, WorktreeMoveError};
use instrukt_core::home::Home;
use instrukt_core::ids::TodoSlug;

use super::_error::WorkError;
use super::_model::{ReleasedBranch, TodoRecord};
use super::_worktrees::{self, Checkout, Kept, Worktree, ref_tip, worktrees};

/// Prefix of a withdrawal's staging location beside a worktree.
const STAGING_PREFIX: &str = ".instrukt-wd-";

/// Resources prepared and released prior to committing `TodoStatus::Removed`,
/// together with the recovery branch snapshot to compare-and-delete immediately
/// after the withdrawal transaction commits.
pub(super) struct PreparedWithdrawal {
    /// Original paths of the worktrees released for this withdrawal.
    pub worktrees: Vec<PathBuf>,
    /// Local work branch and its exact commit SHA recorded before deletion.
    pub branch: Option<ReleasedBranch>,
}

/// Unified per-computer worktree-release lock (`state/worktree-release.lock`),
/// acquired blocking by interactive `instrukt todo remove` and strictly before
/// `state/writer.lock`.
pub(super) struct WorktreeReleaseLock {
    _guard: instrukt_core::fsx::LockGuard,
}

impl WorktreeReleaseLock {
    /// How long an interactive withdrawal waits for another worktree release on
    /// this computer.
    const TIMEOUT: Duration = Duration::from_secs(60);

    pub fn acquire(home: &Home) -> Result<Self, WorkError> {
        let path = home.worktree_release_lock_file();
        instrukt_core::state_db::refuse_link("the worktree release lock", &path)
            .map_err(instrukt_core::state_db::StateDbError::from)?;
        match instrukt_core::fsx::LockGuard::acquire(&path, Self::TIMEOUT) {
            Ok(guard) => Ok(Self { _guard: guard }),
            Err(instrukt_core::fsx::FsError::LockTimeout { .. }) => Err(WorkError::refused(
                "another worktree release on this computer is still running; nothing was done. Run the command again once it has ended",
            )),
            Err(err) => Err(err.into()),
        }
    }
}

/// Refuses releasing `worktree` when git locks it or it holds uncommitted work,
/// naming it at `named` (`UC-TD5`).
fn check_worktree(worktree: &Worktree, named: &Path) -> Result<(), WorkError> {
    match _worktrees::kept(worktree)? {
        None => Ok(()),
        Some(Kept::Locked(reason)) => {
            let why = if reason.is_empty() {
                String::new()
            } else {
                format!(" ({reason})")
            };
            Err(WorkError::refused(format!(
                "the worktree {} is locked{why}; unlock it with `git worktree unlock`, then withdraw again",
                named.display()
            )))
        }
        Some(Kept::Uncommitted) => Err(WorkError::refused(format!(
            "the worktree {} holds uncommitted changes; commit or discard them, then withdraw again",
            named.display()
        ))),
    }
}

/// `<root>/.instrukt/workspace/<slug>`.
fn workspace_path(root: &Path, slug: &TodoSlug) -> PathBuf {
    root.join(".instrukt").join("workspace").join(slug.as_str())
}

enum WorkspaceState {
    Absent,
    Empty(PathBuf),
}

fn check_workspace(path: &Path) -> Result<WorkspaceState, WorkError> {
    if !_worktrees::exists(path).map_err(|source| WorkError::Io {
        path: path.to_path_buf(),
        source,
    })? {
        return Ok(WorkspaceState::Absent);
    }
    let mut entries = std::fs::read_dir(path).map_err(|source| WorkError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    match entries.next() {
        Some(Ok(_)) => Err(WorkError::refused(format!(
            "the workspace {} still holds files; keep or remove them, then withdraw again",
            path.display()
        ))),
        None => Ok(WorkspaceState::Empty(path.to_path_buf())),
        Some(Err(source)) => Err(WorkError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

struct OwnedWorktree {
    original: PathBuf,
    staging: PathBuf,
    already_staged: bool,
    checkout: Option<Checkout>,
    worktree: Worktree,
}

/// Discover every non-primary, non-prunable linked worktree belonging to
/// `record`: bound by its session bindings (at its path or interrupted staging
/// path) or carrying its work branch checked out.
fn discover_owned_worktrees(
    root: &Path,
    record: &TodoRecord,
) -> Result<Vec<OwnedWorktree>, WorkError> {
    let listed = worktrees(root)?;
    let main = listed.first().map(|w| w.path.clone());
    let staged_bound: Vec<(PathBuf, PathBuf)> = record
        .bindings
        .iter()
        .filter_map(|b| b.worktree.as_ref())
        .filter_map(|orig| {
            _worktrees::staging_path(orig, STAGING_PREFIX, &record.id)
                .map(|staging| (staging, orig.clone()))
        })
        .collect();

    let mut owned = Vec::new();
    for worktree in listed.into_iter().skip(1).filter(|w| !w.prunable) {
        if main.as_ref() == Some(&worktree.path) {
            continue;
        }
        let bound_exact = record
            .bindings
            .iter()
            .any(|b| b.worktree.as_ref() == Some(&worktree.path));
        let bound_staged = staged_bound
            .iter()
            .find(|(staging, _)| *staging == worktree.path)
            .map(|(_, original)| original.clone());
        let on_branch = worktree.branch.is_some() && worktree.branch == record.branch;

        let (original, already_staged) = if bound_exact {
            (worktree.path.clone(), false)
        } else if let Some(original) = bound_staged {
            (original, true)
        } else if on_branch {
            (worktree.path.clone(), false)
        } else {
            continue;
        };

        if owned.iter().any(|o: &OwnedWorktree| o.original == original) {
            continue;
        }
        let staging =
            _worktrees::staging_path(&original, STAGING_PREFIX, &record.id).ok_or_else(|| {
                WorkError::refused(format!(
                    "the worktree {} has no directory beside it to be released from",
                    original.display()
                ))
            })?;
        let checkout = _worktrees::checkout(&worktree);
        owned.push(OwnedWorktree {
            original,
            staging,
            already_staged,
            checkout,
            worktree,
        });
    }
    Ok(owned)
}

/// Preflight all working resources of `record` (refusing before releasing
/// anything when uncommitted work, locked worktrees, non-empty workspace, or a
/// primary-checkout branch conflict is found), then release linked worktrees
/// via `git::move_aside_and_remove`, remove any empty task workspace, and
/// capture the exact local work branch tip to record durably in the withdrawal
/// transaction before deleting the branch.
pub(super) fn release_worktrees_and_prepare_branch(
    root: &Path,
    record: &TodoRecord,
) -> Result<PreparedWithdrawal, WorkError> {
    let owned = discover_owned_worktrees(root, record)?;
    for item in &owned {
        check_worktree(&item.worktree, &item.original)?;
    }
    let workspace = check_workspace(&workspace_path(root, &record.slug))?;

    if let Some(name) = &record.branch
        && ref_tip(root, &format!("refs/heads/{name}"))?.is_some()
    {
        let current = git::run(root, ["rev-parse", "--symbolic-full-name", "HEAD"])?;
        if current.trim() == format!("refs/heads/{name}") {
            return Err(WorkError::refused(format!(
                "the work branch `{name}` is checked out in the project; switch away from it, then withdraw again"
            )));
        }
    }

    let mut released_worktrees = Vec::with_capacity(owned.len());
    for item in &owned {
        let outcome = git::move_aside_and_remove(
            root,
            &item.original,
            &item.staging,
            item.already_staged,
            |staged| {
                if _worktrees::checkout(staged) != item.checkout {
                    return Err(WorkError::refused(format!(
                        "the worktree {} changed checkout during withdrawal; left intact",
                        item.original.display()
                    )));
                }
                check_worktree(staged, &item.original)
            },
        )
        .map_err(|err| match err {
            WorktreeMoveError::Io { path, source } => WorkError::Io { path, source },
            WorktreeMoveError::Git(err) => WorkError::from(err),
        })?;
        match outcome {
            MoveRemoveOutcome::Removed => released_worktrees.push(item.original.clone()),
            MoveRemoveOutcome::Kept {
                cause,
                restore_note,
            } => {
                let message = match cause {
                    MoveAsideKeep::Recheck(err) => match restore_note {
                        Some(note) => format!("{err}{note}"),
                        None => err.to_string(),
                    },
                    other => match restore_note {
                        Some(note) => format!(
                            "the worktree {} could not be released: {other}{note}",
                            item.original.display()
                        ),
                        None => format!(
                            "the worktree {} could not be released: {other}",
                            item.original.display()
                        ),
                    },
                };
                return Err(WorkError::refused(message));
            }
        }
    }

    if let WorkspaceState::Empty(ws_path) = workspace {
        match instrukt_core::fsx::remove_dir(&ws_path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) if err.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                return Err(WorkError::refused(format!(
                    "the workspace {} still holds files; keep or remove them, then withdraw again",
                    ws_path.display()
                )));
            }
            Err(source) => {
                return Err(WorkError::Io {
                    path: ws_path,
                    source,
                });
            }
        }
    }

    let branch = match &record.branch {
        Some(name) => match ref_tip(root, &format!("refs/heads/{name}"))? {
            Some(head) => {
                if let Some(holder) = worktrees(root)?
                    .into_iter()
                    .find(|w| !w.prunable && w.branch.as_deref() == Some(name.as_str()))
                {
                    return Err(WorkError::refused(format!(
                        "the work branch `{name}` is checked out in {}; switch away from it, then withdraw again",
                        holder.path.display()
                    )));
                }
                Some(ReleasedBranch {
                    name: name.clone(),
                    head,
                })
            }
            None => None,
        },
        None => None,
    };

    Ok(PreparedWithdrawal {
        worktrees: released_worktrees,
        branch,
    })
}

/// Compare-and-deletes `refs/heads/<branch.name>` against the exact commit SHA
/// already recorded durably on the withdrawn todo record. Leaves any newer
/// commit intact if the branch advanced concurrently.
pub(super) fn delete_released_branch(root: &Path, branch: &ReleasedBranch) {
    let reference = format!("refs/heads/{}", branch.name);
    match git::run(root, ["update-ref", "-d", &reference, branch.head.as_str()]) {
        Ok(_) => {}
        Err(err) => {
            if matches!(ref_tip(root, &reference), Ok(None)) {
                return;
            }
            tracing::warn!(
                event = "work_withdrawal_branch_delete_skipped",
                branch = %branch.name,
                head = %branch.head,
                error = %err,
                "local work branch was not deleted after withdrawal commit; recovery SHA is recorded"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git_ok(dir: &Path, args: impl IntoIterator<Item = &'static str>) -> String {
        let args: Vec<&str> = args.into_iter().collect();
        let out = Command::new("git")
            .args(&args)
            .current_dir(dir)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[test]
    fn compare_and_delete_preserves_branch_that_advanced_past_recorded_head() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path();
        git_ok(repo, ["init", "-q", "-b", "main"]);
        git_ok(repo, ["config", "user.email", "test@example.com"]);
        git_ok(repo, ["config", "user.name", "Test"]);
        std::fs::write(repo.join("a.txt"), "1\n").unwrap();
        git_ok(repo, ["add", "."]);
        git_ok(repo, ["commit", "-q", "-m", "init"]);

        git_ok(repo, ["checkout", "-q", "-b", "feat/work"]);
        std::fs::write(repo.join("b.txt"), "2\n").unwrap();
        git_ok(repo, ["add", "."]);
        git_ok(repo, ["commit", "-q", "-m", "recorded"]);
        let recorded =
            instrukt_core::ids::CommitSha::parse(&git_ok(repo, ["rev-parse", "HEAD"])).unwrap();

        std::fs::write(repo.join("c.txt"), "3\n").unwrap();
        git_ok(repo, ["add", "."]);
        git_ok(repo, ["commit", "-q", "-m", "newer"]);
        let newer =
            instrukt_core::ids::CommitSha::parse(&git_ok(repo, ["rev-parse", "HEAD"])).unwrap();
        git_ok(repo, ["checkout", "-q", "main"]);

        delete_released_branch(
            repo,
            &ReleasedBranch {
                name: "feat/work".into(),
                head: recorded,
            },
        );
        assert_eq!(
            ref_tip(repo, "refs/heads/feat/work").unwrap(),
            Some(newer.clone()),
            "CAS must preserve a branch that advanced beyond the recorded SHA"
        );

        delete_released_branch(
            repo,
            &ReleasedBranch {
                name: "feat/work".into(),
                head: newer,
            },
        );
        assert_eq!(
            ref_tip(repo, "refs/heads/feat/work").unwrap(),
            None,
            "CAS deletes the branch when tip matches the recorded SHA"
        );
    }
}
