//! Read-only mechanical checkout facts and stuck-state identities for the
//! `checkout` upkeep area (`project/instrukt/spec/domain/runner`,
//! *Maintenance attention*). Never mutates tracked files or the Git object store.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::Path;

use instrukt_core::git;
use instrukt_core::ids::ProjectSlug;

use crate::self_update::_state::redact_error;
use crate::sources::{CANONICAL_REMOTE, MainObservation, SourceError, SyncRefusal};

use super::{CheckoutRefusal, CheckoutStalled, UpkeepFact, UpkeepObservation, stuck_state_digest};

/// Builds a `checkout` stuck observation from a `synchronize_main` refusal,
/// computing read-only clearability facts (`remote_holds_changes`, `clean`,
/// `unique_commits`) only on refusal. Returns `None` when `error` is not a
/// structured sync refusal.
pub fn observe_checkout_sync_error(
    project: &ProjectSlug,
    root: &Path,
    observed: &MainObservation,
    error: &SourceError,
) -> Option<UpkeepObservation> {
    let SourceError::Sync { refusal, .. } = error else {
        return None;
    };
    let branch = git::default_branch(root, CANONICAL_REMOTE).unwrap_or_else(|_| "main".into());
    let checked_out = current_branch(root);
    let local_head = git::run(
        root,
        ["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )
    .ok();
    let remote_main = observed
        .remote_main
        .as_ref()
        .map(|sha| sha.as_str().to_owned());

    let (refusal_kind, changed_paths, remote_holds_changes, clean, unique_commits, failure) =
        match refusal {
            SyncRefusal::LocalChanges => {
                let entries = porcelain_entries(root);
                let changed_paths = sorted_changed_paths(&entries);
                let remote_holds = remote_main
                    .as_deref()
                    .filter(|_| !entries.is_empty())
                    .map(|rm| remote_holds_all_changes(root, rm, &entries));
                (
                    CheckoutRefusal::LocalChanges,
                    changed_paths,
                    remote_holds,
                    None,
                    Vec::new(),
                    None,
                )
            }
            SyncRefusal::WrongBranch => {
                let is_clean =
                    git::run(root, ["status", "--porcelain=v1", "--untracked-files=all"])
                        .ok()
                        .map(|out| out.trim().is_empty());
                (
                    CheckoutRefusal::WrongBranch,
                    Vec::new(),
                    None,
                    is_clean,
                    Vec::new(),
                    None,
                )
            }
            SyncRefusal::Diverged => {
                let commits = match (remote_main.as_deref(), local_head.as_deref()) {
                    (Some(rm), Some(lh)) => unique_local_commits(root, rm, lh),
                    _ => Vec::new(),
                };
                (
                    CheckoutRefusal::Diverged,
                    Vec::new(),
                    None,
                    None,
                    commits,
                    None,
                )
            }
            SyncRefusal::FastForwardFailed(detail) => (
                CheckoutRefusal::FastForwardFailed,
                Vec::new(),
                None,
                None,
                Vec::new(),
                Some(redact_error(detail)),
            ),
        };

    let stuck_state = checkout_stuck_state(
        refusal_kind,
        local_head.as_deref(),
        checked_out.as_deref(),
        &changed_paths,
        remote_holds_changes,
        clean,
        &unique_commits,
    );

    Some(UpkeepObservation::stuck(
        stuck_state.clone(),
        UpkeepFact::CheckoutStalled(CheckoutStalled {
            project: project.clone(),
            stuck_state,
            refusal: refusal_kind,
            branch,
            checked_out,
            local_head,
            remote_main,
            changed_paths,
            remote_holds_changes,
            clean,
            unique_commits,
            failure,
        }),
    ))
}

/// Builds a `checkout` stuck observation when observing remote main failed
/// with a non-transient defect.
pub fn observe_checkout_remote_defect(
    project: &ProjectSlug,
    root: &Path,
    error: &SourceError,
) -> UpkeepObservation {
    let branch = git::default_branch(root, CANONICAL_REMOTE).unwrap_or_else(|_| "main".into());
    let checked_out = current_branch(root);
    let local_head = git::run(
        root,
        ["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )
    .ok();
    let failure = redact_error(&error.to_string());
    let stuck_state = checkout_stuck_state(
        CheckoutRefusal::RemoteUnobservable,
        local_head.as_deref(),
        checked_out.as_deref(),
        &[],
        None,
        None,
        &[],
    );
    UpkeepObservation::stuck(
        stuck_state.clone(),
        UpkeepFact::CheckoutStalled(CheckoutStalled {
            project: project.clone(),
            stuck_state,
            refusal: CheckoutRefusal::RemoteUnobservable,
            branch,
            checked_out,
            local_head,
            remote_main: None,
            changed_paths: Vec::new(),
            remote_holds_changes: None,
            clean: None,
            unique_commits: Vec::new(),
            failure: Some(failure),
        }),
    )
}

/// Computes the checkout `stuck_state` digest from `(refusal_kind, local_head)`
/// plus refusal-specific clearability facts, explicitly excluding `remote_main`
/// SHA and free-text `failure`.
pub fn checkout_stuck_state(
    refusal: CheckoutRefusal,
    local_head: Option<&str>,
    checked_out: Option<&str>,
    changed_paths: &[String],
    remote_holds_changes: Option<bool>,
    clean: Option<bool>,
    unique_commits: &[String],
) -> String {
    let mut parts: Vec<&str> = vec![refusal.as_str(), local_head.unwrap_or("")];
    match refusal {
        CheckoutRefusal::LocalChanges => {
            parts.push(match remote_holds_changes {
                Some(true) => "remote_holds:true",
                Some(false) => "remote_holds:false",
                None => "remote_holds:unknown",
            });
            for path in changed_paths {
                parts.push(path.as_str());
            }
        }
        CheckoutRefusal::WrongBranch => {
            parts.push(checked_out.unwrap_or(""));
            parts.push(match clean {
                Some(true) => "clean:true",
                Some(false) => "clean:false",
                None => "clean:unknown",
            });
        }
        CheckoutRefusal::Diverged => {
            for commit in unique_commits {
                parts.push(commit.as_str());
            }
        }
        CheckoutRefusal::FastForwardFailed | CheckoutRefusal::RemoteUnobservable => {}
    }
    stuck_state_digest(&parts)
}

fn current_branch(root: &Path) -> Option<String> {
    let out = git::run_output(root, ["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

struct StatusEntry {
    index_status: u8,
    path: String,
    orig_path: Option<String>,
}

fn porcelain_entries(root: &Path) -> Vec<StatusEntry> {
    let Ok(output) = git::run_output(
        root,
        ["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    ) else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    parse_porcelain_z(&output.stdout)
}

fn parse_porcelain_z(bytes: &[u8]) -> Vec<StatusEntry> {
    let mut records = bytes.split(|b| *b == 0);
    let mut entries = Vec::new();
    while let Some(rec) = records.next() {
        if rec.len() < 4 || rec[2] != b' ' {
            continue;
        }
        let x = rec[0];
        let y = rec[1];
        let path = String::from_utf8_lossy(&rec[3..]).into_owned();
        let orig_path = if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            records
                .next()
                .map(|orig| String::from_utf8_lossy(orig).into_owned())
        } else {
            None
        };
        entries.push(StatusEntry {
            index_status: x,
            path,
            orig_path,
        });
    }
    entries
}

fn sorted_changed_paths(entries: &[StatusEntry]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for entry in entries {
        set.insert(entry.path.clone());
        if let Some(orig) = &entry.orig_path {
            set.insert(orig.clone());
        }
    }
    set.into_iter().collect()
}

/// Read-only byte-equality check proving whether `remote_main` already holds
/// every local change (absent == absent; regular files compared via read-only
/// `git hash-object` without `-w` against `git rev-parse <remote_main>:<path>`;
/// staged changes also checked against the index blob). Non-regular files fail
/// closed as `false`.
pub fn remote_holds_paths(root: &Path, remote_main: &str) -> bool {
    let entries = porcelain_entries(root);
    !entries.is_empty() && remote_holds_all_changes(root, remote_main, &entries)
}

fn remote_holds_all_changes(root: &Path, remote_main: &str, entries: &[StatusEntry]) -> bool {
    for entry in entries {
        if !path_matches_remote(root, remote_main, &entry.path, entry.index_status) {
            return false;
        }
        if let Some(orig) = &entry.orig_path
            && !path_matches_remote(root, remote_main, orig, entry.index_status)
        {
            return false;
        }
    }
    true
}

fn path_matches_remote(root: &Path, remote_main: &str, path: &str, index_status: u8) -> bool {
    let local_blob = match local_worktree_blob(root, path) {
        Some(blob) => blob,
        None => return false,
    };
    let remote_blob = match remote_tree_blob(root, remote_main, path) {
        Some(blob) => blob,
        None => return false,
    };
    if local_blob != remote_blob {
        return false;
    }
    if index_status != b' ' && index_status != b'?' {
        let Some(index_blob) = index_stage_blob(root, path) else {
            return false;
        };
        if index_blob != remote_blob {
            return false;
        }
    }
    true
}

/// Returns `Some(Some(sha))` for a regular file via read-only `git hash-object`
/// (no `-w`), `Some(None)` if absent on disk, or `None` for symlinks/dirs/errors
/// (failing closed so non-regular entries never claim zero-loss).
fn local_worktree_blob(root: &Path, path: &str) -> Option<Option<String>> {
    let full = root.join(path);
    match std::fs::symlink_metadata(&full) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
        Ok(meta) if !meta.file_type().is_file() => None,
        Ok(_) => git::run(
            root,
            [
                OsStr::new("hash-object"),
                OsStr::new("--"),
                OsStr::new(path),
            ],
        )
        .ok()
        .map(|sha| Some(sha.trim().to_owned())),
    }
}

/// Returns `Some(Some(sha))` when `remote_main:path` is a blob, `Some(None)`
/// when absent on `remote_main`, or `None` if it is a tree/submodule or unreadable.
fn remote_tree_blob(root: &Path, remote_main: &str, path: &str) -> Option<Option<String>> {
    let spec = format!("{remote_main}:{path}");
    let out = git::run_output(root, ["rev-parse", "--verify", "--quiet", &spec]).ok()?;
    if !out.status.success() {
        return Some(None);
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let kind = git::run(root, ["cat-file", "-t", &sha]).ok()?;
    if kind.trim() != "blob" {
        return None;
    }
    Some(Some(sha))
}

/// Returns `Some(Some(sha))` when `:path` is a blob in the index, `Some(None)`
/// when absent from the index, or `None` for non-blobs/unreadable entries.
fn index_stage_blob(root: &Path, path: &str) -> Option<Option<String>> {
    let spec = format!(":{path}");
    let out = git::run_output(root, ["rev-parse", "--verify", "--quiet", &spec]).ok()?;
    if !out.status.success() {
        return Some(None);
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let kind = git::run(root, ["cat-file", "-t", &sha]).ok()?;
    if kind.trim() != "blob" {
        return None;
    }
    Some(Some(sha))
}

/// Returns local commits in `local_head` whose patch is NOT already applied on
/// `remote_main` (`git cherry <remote_main> <local_head>`, `+ ` entries).
pub fn unique_local_commits(root: &Path, remote_main: &str, local_head: &str) -> Vec<String> {
    let Ok(output) = git::run(root, ["cherry", remote_main, local_head]) else {
        return Vec::new();
    };
    let mut commits: Vec<String> = output
        .lines()
        .filter_map(|line| line.strip_prefix("+ "))
        .map(|sha| sha.trim().to_owned())
        .collect();
    commits.sort();
    commits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_stuck_state_ignores_unrelated_remote_main_and_failure_text() {
        let paths = vec!["instrukt.yaml".to_owned()];
        let before = checkout_stuck_state(
            CheckoutRefusal::LocalChanges,
            Some("aaaa"),
            Some("main"),
            &paths,
            Some(false),
            None,
            &[],
        );
        // Same local_head, same paths, same remote_holds_changes -> identical digest
        let same = checkout_stuck_state(
            CheckoutRefusal::LocalChanges,
            Some("aaaa"),
            Some("main"),
            &paths,
            Some(false),
            None,
            &[],
        );
        assert_eq!(before, same);

        // Once remote_main supersedes the local diff (remote_holds_changes flips true), digest changes!
        let superseded = checkout_stuck_state(
            CheckoutRefusal::LocalChanges,
            Some("aaaa"),
            Some("main"),
            &paths,
            Some(true),
            None,
            &[],
        );
        assert_ne!(before, superseded);

        // Diverged digest depends on unique_commits, not remote_main.
        let div_a = checkout_stuck_state(
            CheckoutRefusal::Diverged,
            Some("aaaa"),
            Some("main"),
            &[],
            None,
            None,
            &["1111".into()],
        );
        let div_cleared_patch = checkout_stuck_state(
            CheckoutRefusal::Diverged,
            Some("aaaa"),
            Some("main"),
            &[],
            None,
            None,
            &[],
        );
        assert_ne!(div_a, div_cleared_patch);

        // WrongBranch digest changes when dirty/clean flips or checked_out branch changes.
        let wb_clean = checkout_stuck_state(
            CheckoutRefusal::WrongBranch,
            Some("aaaa"),
            Some("feature/a"),
            &[],
            None,
            Some(true),
            &[],
        );
        let wb_dirty = checkout_stuck_state(
            CheckoutRefusal::WrongBranch,
            Some("aaaa"),
            Some("feature/a"),
            &[],
            None,
            Some(false),
            &[],
        );
        assert_ne!(wb_clean, wb_dirty);
    }

    #[test]
    fn porcelain_z_parses_modified_untracked_and_renamed_paths() {
        let raw = b" M a file.txt\0?? untracked.txt\0R  new name.txt\0old name.txt\0";
        let entries = parse_porcelain_z(raw);
        let paths = sorted_changed_paths(&entries);
        assert_eq!(
            paths,
            vec![
                "a file.txt",
                "new name.txt",
                "old name.txt",
                "untracked.txt"
            ]
        );
    }
}
