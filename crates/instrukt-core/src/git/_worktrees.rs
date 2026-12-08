//! Mechanical Git worktree and branch release primitives shared by `work`
//! (delivered-todo and withdrawal release) and `runner` (ad-hoc submission and
//! post-merge reclamation). Carries zero domain policy.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sha2::Digest as _;

use crate::ids::CommitSha;

use super::{GitError, answers, run, run_remote};

/// A worktree of a repository as `git worktree list --porcelain` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// The commit checked out, when reported as a valid commit SHA.
    pub head: Option<CommitSha>,
    /// The attached local branch name (without `refs/heads/`).
    pub branch: Option<String>,
    /// Why it is locked, when locked (`""` for no reason given).
    pub locked: Option<String>,
    /// Whether git reports it prunable (its recorded directory is gone).
    pub prunable: bool,
}

/// The repository's worktrees, with the primary checkout at index 0.
pub fn worktrees(root: &Path) -> Result<Vec<Worktree>, GitError> {
    Ok(parse_worktrees(&run(
        root,
        ["worktree", "list", "--porcelain"],
    )?))
}

/// Parses `git worktree list --porcelain` output into [`Worktree`] records,
/// preserving the primary checkout at index 0.
pub fn parse_worktrees(listed: &str) -> Vec<Worktree> {
    let mut found: Vec<Worktree> = Vec::new();
    for line in listed.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            found.push(Worktree {
                path: PathBuf::from(path),
                head: None,
                branch: None,
                locked: None,
                prunable: false,
            });
        } else if let Some(last) = found.last_mut() {
            if let Some(head) = line.strip_prefix("HEAD ") {
                last.head = CommitSha::parse(head).ok();
            } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
                last.branch = Some(branch.to_owned());
            } else if line == "locked" {
                last.locked = Some(String::new());
            } else if let Some(reason) = line.strip_prefix("locked ") {
                last.locked = Some(reason.to_owned());
            } else if line == "prunable" || line.starts_with("prunable ") {
                last.prunable = true;
            }
        }
    }
    found
}

/// Canonicalizes `path` when present on disk, or canonicalizes its longest
/// existing ancestor and re-attaches the missing relative suffix so removed
/// paths and symlinked parents compare identically across Git and SQLite.
pub fn canonical_path(path: &Path) -> PathBuf {
    match path.canonicalize() {
        Ok(resolved) => resolved,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => canonical_path(parent).join(name),
            _ => path.to_path_buf(),
        },
    }
}

/// Why Git keeps a worktree from being released.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeKept {
    /// It is locked, with the reason Git records (`""` for none given).
    Locked(String),
    /// It holds staged, unstaged, or untracked uncommitted changes.
    Uncommitted,
}

/// Checks whether Git keeps `worktree` by its lock or uncommitted work.
/// A status Git could not read fails closed as an error.
pub fn worktree_kept(worktree: &Worktree) -> Result<Option<WorktreeKept>, GitError> {
    if let Some(reason) = &worktree.locked {
        return Ok(Some(WorktreeKept::Locked(reason.clone())));
    }
    let changes = run(
        &worktree.path,
        ["status", "--porcelain", "--untracked-files=all"],
    )?;
    if changes.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(WorktreeKept::Uncommitted))
    }
}

/// Deterministic staging location beside `path` in the same parent directory
/// so `git worktree move` performs one rename, bounded within 255 bytes.
pub fn staging_path(path: &Path, prefix: &str, key_hex: &str) -> Option<PathBuf> {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(_)) => Some(parent.join(staging_name(path, prefix, key_hex))),
        _ => None,
    }
}

fn staging_name(path: &Path, prefix: &str, key_hex: &str) -> String {
    let digest = sha2::Sha256::digest(path.as_os_str().as_encoded_bytes());
    format!("{prefix}{key_hex}-{}", hex::encode(&digest[..8]))
}

/// Whether anything exists at `path` (without following symlinks); I/O errors
/// propagate rather than collapsing to `false`.
pub fn path_exists(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// Failure during the pre-staging existence check or initial move-aside.
#[derive(Debug, thiserror::Error)]
pub enum WorktreeMoveError {
    #[error("cannot inspect {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Git(#[from] GitError),
}

/// Why the move-aside → recheck → remove → restore protocol kept a worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveAsideKeep<K> {
    StagingOccupied(PathBuf),
    WorktreeListFailed(String),
    StagingMissing,
    Recheck(K),
    RemoveFailed(String),
}

impl<K: std::fmt::Display> std::fmt::Display for MoveAsideKeep<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StagingOccupied(staging) => {
                write!(
                    f,
                    "something is at {}, where it is moved to",
                    staging.display()
                )
            }
            Self::WorktreeListFailed(error) => {
                write!(f, "git's worktree list could not be read: {error}")
            }
            Self::StagingMissing => f.write_str("git no longer lists it where it was moved to"),
            Self::Recheck(cause) => write!(f, "{cause}"),
            Self::RemoveFailed(error) => f.write_str(error),
        }
    }
}

/// Outcome of the move-aside → recheck → remove → restore protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveRemoveOutcome<K> {
    Removed,
    Kept {
        cause: MoveAsideKeep<K>,
        restore_note: Option<String>,
    },
}

/// Moves `original` aside to `staging` (unless `already_staged`), re-locates
/// it in Git's worktree list, invokes `recheck` on the staged worktree, and
/// runs `git worktree remove`. Any failure after move-aside restores the
/// worktree to `original` when free and reports the typed cause plus any
/// restore note in [`MoveRemoveOutcome::Kept`].
pub fn move_aside_and_remove<K>(
    root: &Path,
    original: &Path,
    staging: &Path,
    already_staged: bool,
    mut recheck: impl FnMut(&Worktree) -> Result<(), K>,
) -> Result<MoveRemoveOutcome<K>, WorktreeMoveError> {
    if !already_staged {
        if path_exists(staging).map_err(|source| WorktreeMoveError::Io {
            path: staging.to_path_buf(),
            source,
        })? {
            return Ok(MoveRemoveOutcome::Kept {
                cause: MoveAsideKeep::StagingOccupied(staging.to_path_buf()),
                restore_note: None,
            });
        }
        run(root, worktree_command("move", original, Some(staging)))?;
    }

    let expected_staging = canonical_path(staging);
    let removal = (|| -> Result<(), MoveAsideKeep<K>> {
        let staged = worktrees(root)
            .map_err(|error| MoveAsideKeep::WorktreeListFailed(error.to_string()))?
            .into_iter()
            .skip(1)
            .filter(|listed| !listed.prunable)
            .find(|listed| canonical_path(&listed.path) == expected_staging)
            .ok_or(MoveAsideKeep::StagingMissing)?;
        recheck(&staged).map_err(MoveAsideKeep::Recheck)?;
        run(root, worktree_command("remove", &staged.path, None))
            .map(|_| ())
            .map_err(|error| MoveAsideKeep::RemoveFailed(error.to_string()))
    })();

    match removal {
        Ok(()) => Ok(MoveRemoveOutcome::Removed),
        Err(cause) => {
            let restore_note = match path_exists(original) {
                Ok(true) => Some(format!(
                    "; it stays at {} since something is at its path",
                    staging.display()
                )),
                Ok(false) => match run(root, worktree_command("move", staging, Some(original))) {
                    Ok(_) => None,
                    Err(error) => Some(format!(
                        "; moving it back from {} failed, so it stays there: {error}",
                        staging.display()
                    )),
                },
                Err(error) => Some(format!(
                    "; whether its path is free could not be read ({error}), so it stays at {}",
                    staging.display()
                )),
            };
            Ok(MoveRemoveOutcome::Kept {
                cause,
                restore_note,
            })
        }
    }
}

/// The commit ref `reference` points to, or `None` when Git reports no such
/// ref. Non-commit objects or Git errors fail closed.
pub fn ref_tip(root: &Path, reference: &str) -> Result<Option<CommitSha>, GitError> {
    let listed = run(
        root,
        [
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            reference,
        ],
    )?;
    for line in listed.lines() {
        if let Some((sha, name)) = line.split_once(' ')
            && name == reference
        {
            let sha = CommitSha::parse(sha).map_err(|err| GitError::Failed {
                dir: root.to_path_buf(),
                args: format!("for-each-ref {reference}"),
                status: "invalid object".into(),
                stderr: format!("git reports {reference} at {sha}, not a commit: {err}"),
            })?;
            return Ok(Some(sha));
        }
    }
    Ok(None)
}

/// Compare-and-swap deletion of local branch `refs/heads/<branch>` at
/// `expected_tip`.
pub fn delete_local_branch_cas(
    root: &Path,
    branch: &str,
    expected_tip: &CommitSha,
) -> Result<(), GitError> {
    let reference = format!("refs/heads/{branch}");
    run(
        root,
        ["update-ref", "-d", &reference, expected_tip.as_str()],
    )?;
    Ok(())
}

/// Outcome of lease-safe remote branch deletion on `remote`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginBranchOutcome {
    /// Remote branch was deleted lease-safely (removing its tracking ref too).
    Removed,
    /// Remote branch was absent (either no tracking ref or already absent on
    /// `remote` with its stale tracking ref pruned).
    AlreadyAbsent,
    /// Remote branch holds commits beyond `handed_head` and was left untouched.
    Advanced,
    /// A transient Git, remote, or network failure prevented completion;
    /// cleanup remains owed for retry.
    TransientError(String),
}

/// Deletes `branch` on `remote` lease-safely against `remote`'s live tip when
/// that tip holds no commits beyond `handed_head`, using `GIT_TERMINAL_PROMPT=0`
/// (`run_remote`). Prunes stale tracking refs when `branch` is already absent
/// on `remote`.
pub fn delete_origin_branch_safe(
    root: &Path,
    remote: &str,
    branch: &str,
    handed_head: &CommitSha,
) -> OriginBranchOutcome {
    let tracking = format!("refs/remotes/{remote}/{branch}");
    let listed = match ref_tip(root, &tracking) {
        Ok(Some(tip)) => tip,
        Ok(None) => return OriginBranchOutcome::AlreadyAbsent,
        Err(error) => return OriginBranchOutcome::TransientError(error.to_string()),
    };

    let remote_ref = format!("refs/heads/{branch}");
    let advertised = match run_remote(root, ["ls-remote", remote, remote_ref.as_str()]) {
        Ok(advertised) => advertised,
        Err(error) => {
            return OriginBranchOutcome::TransientError(format!(
                "{remote} could not be read: {error}"
            ));
        }
    };

    let mut on_origin: Option<CommitSha> = None;
    for line in advertised.lines() {
        if let Some((sha, name)) = line.split_once('\t')
            && name == remote_ref
        {
            match CommitSha::parse(sha) {
                Ok(parsed) => {
                    on_origin = Some(parsed);
                    break;
                }
                Err(error) => {
                    return OriginBranchOutcome::TransientError(format!(
                        "{remote} advertised {remote_ref} at {sha}, not a commit: {error}"
                    ));
                }
            }
        }
    }

    let Some(tip) = on_origin else {
        return match run(root, ["update-ref", "-d", &tracking, listed.as_str()]) {
            Ok(_) => OriginBranchOutcome::AlreadyAbsent,
            Err(error) => OriginBranchOutcome::TransientError(error.to_string()),
        };
    };

    if tip != listed {
        match answers(root, ["cat-file", "-e", tip.as_str()]) {
            Ok(true) => {}
            Ok(false) => {
                let refspec = format!("+{remote_ref}:{tracking}");
                if let Err(error) = run_remote(root, ["fetch", "--quiet", remote, refspec.as_str()])
                {
                    return OriginBranchOutcome::TransientError(format!(
                        "{remote}'s tip {tip} could not be fetched: {error}"
                    ));
                }
            }
            Err(error) => return OriginBranchOutcome::TransientError(error.to_string()),
        }
    }

    match answers(
        root,
        [
            "merge-base",
            "--is-ancestor",
            tip.as_str(),
            handed_head.as_str(),
        ],
    ) {
        Ok(true) => {}
        Ok(false) => return OriginBranchOutcome::Advanced,
        Err(error) => return OriginBranchOutcome::TransientError(error.to_string()),
    }

    let lease = format!("--force-with-lease={remote_ref}:{tip}");
    match run_remote(
        root,
        [
            "push",
            "--quiet",
            lease.as_str(),
            remote,
            "--delete",
            remote_ref.as_str(),
        ],
    ) {
        Ok(_) => OriginBranchOutcome::Removed,
        Err(error) => OriginBranchOutcome::TransientError(error.to_string()),
    }
}

fn worktree_command(verb: &str, path: &Path, to: Option<&Path>) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["worktree".into(), verb.into(), path.into()];
    if let Some(to) = to {
        args.push(to.into());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_worktrees_preserves_primary_branch_locked_detached_and_prunable() {
        let listed = parse_worktrees(
            "worktree /repo\n\
             HEAD aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n\
             branch refs/heads/main\n\
             \n\
             worktree /work/locked-tree\n\
             HEAD bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n\
             branch refs/heads/fix/one\n\
             locked holding steady\n\
             \n\
             worktree /work/prunable-tree\n\
             HEAD cccccccccccccccccccccccccccccccccccccccc\n\
             detached\n\
             prunable gitdir file points to non-existent location\n",
        );
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].path, PathBuf::from("/repo"));
        assert_eq!(listed[0].branch.as_deref(), Some("main"));
        assert!(!listed[0].prunable);
        assert_eq!(listed[1].locked.as_deref(), Some("holding steady"));
        assert_eq!(listed[1].branch.as_deref(), Some("fix/one"));
        assert_eq!(listed[2].branch, None);
        assert!(listed[2].prunable);
    }

    #[test]
    fn canonical_path_resolves_symlinked_ancestors_even_when_leaf_is_absent() -> std::io::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let real = dir.path().join("real");
        std::fs::create_dir_all(&real)?;
        let link = dir.path().join("alias");
        std::os::unix::fs::symlink(&real, &link)?;
        let via_real = canonical_path(&real.join("gone/leaf"));
        let via_link = canonical_path(&link.join("gone/leaf"));
        assert_eq!(via_real, via_link);
        assert!(via_real.ends_with("gone/leaf"));
        Ok(())
    }

    #[test]
    fn staging_name_fits_within_255_bytes_and_distinguishes_siblings() {
        let key = "0".repeat(32);
        let long = PathBuf::from("/work").join("w".repeat(240));
        assert!(staging_name(&long, ".instrukt-ar-", &key).len() <= 255);
        assert_ne!(
            staging_name(Path::new("/work/one"), ".instrukt-ar-", &key),
            staging_name(Path::new("/work/two"), ".instrukt-ar-", &key)
        );
    }
}
