//! Read-only mechanical checkout facts and stuck-state identities for the
//! `checkout` upkeep area (`project/instrukt/spec/domain/runner`,
//! *Maintenance attention*). Never mutates tracked files or the Git object store.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::Path;

use instrukt_core::git;
use instrukt_core::ids::ProjectSlug;

use crate::self_update::_state::redact_error;
use crate::sources::{
    CANONICAL_REMOTE, MainObservation, PorcelainEntry, SourceError, SyncRefusal, blocking_entries,
    read_porcelain_status,
};

use super::{CheckoutRefusal, CheckoutStalled, UpkeepFact, UpkeepObservation, stuck_state_digest};

/// Builds a `checkout` stuck observation from a `synchronize_main` refusal,
/// computing read-only clearability facts (`remote_holds_changes`, `clean`,
/// `unique_commits`) only on refusal. Returns `None` when `error` is not a
/// structured sync refusal or when local canonical branch metadata is
/// unreadable.
pub fn observe_checkout_sync_error(
    project: &ProjectSlug,
    root: &Path,
    observed: &MainObservation,
    error: &SourceError,
) -> Option<UpkeepObservation> {
    let SourceError::Sync { refusal, .. } = error else {
        return None;
    };
    let branch = match git::default_branch(root, CANONICAL_REMOTE) {
        Ok(branch) => branch,
        Err(err) => {
            tracing::warn!(
                event = "maintenance_checkout_inspection_failed",
                project = %project,
                step = "default_branch",
                error = %err
            );
            return None;
        }
    };
    let (checked_out, checked_out_error) = match current_branch(root) {
        Ok(branch_name) => (branch_name, None),
        Err(err) => {
            tracing::warn!(
                event = "maintenance_checkout_inspection_failed",
                project = %project,
                step = "current_branch",
                error = %err
            );
            (None, Some(err))
        }
    };
    let local_head = match git::run(
        root,
        ["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    ) {
        Ok(sha) => Some(sha),
        Err(err) => {
            tracing::warn!(
                event = "maintenance_checkout_inspection_failed",
                project = %project,
                step = "local_head",
                error = %err
            );
            None
        }
    };
    let remote_main = observed
        .remote_main
        .as_ref()
        .map(|sha| sha.as_str().to_owned());

    let mut changed_paths = Vec::new();
    let mut remote_holds_changes = None;
    let mut clean = None;
    let mut unique_commits = Vec::new();
    let mut failure = None;
    let mut inspection_failed = false;

    let refusal_kind = match refusal {
        SyncRefusal::LocalChanges => {
            match read_porcelain_status(root) {
                Ok(status) => {
                    let has_malformed = status.has_malformed_record;
                    let entries = match (local_head.as_deref(), remote_main.as_deref()) {
                        (Some(lh), Some(rm)) => match blocking_entries(root, status, lh, rm) {
                            Ok(entries) => Some(entries),
                            Err(err) => {
                                tracing::warn!(
                                    event = "maintenance_checkout_inspection_failed",
                                    project = %project,
                                    step = "blocking_local_changes",
                                    error = %err
                                );
                                failure = Some(redact_error(&format!(
                                    "blocking local-changes inspection failed: {err}"
                                )));
                                inspection_failed = true;
                                None
                            }
                        },
                        _ => {
                            if status.entries.iter().any(PorcelainEntry::is_untracked) {
                                inspection_failed = true;
                                failure = Some(
                                    "blocking local-changes inspection failed: missing local or remote head"
                                        .to_owned(),
                                );
                            }
                            Some(status.entries)
                        }
                    };
                    if has_malformed {
                        inspection_failed = true;
                        if failure.is_none() {
                            failure = Some(
                                "working-tree status inspection found malformed porcelain record"
                                    .to_owned(),
                            );
                        }
                    }
                    if let Some(entries) = entries {
                        changed_paths = sorted_changed_paths(&entries);
                        if !has_malformed {
                            remote_holds_changes = remote_main
                                .as_deref()
                                .filter(|_| !entries.is_empty())
                                .map(|rm| remote_holds_all_changes(root, rm, &entries));
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        event = "maintenance_checkout_inspection_failed",
                        project = %project,
                        step = "porcelain_status",
                        error = %err
                    );
                    failure = Some(redact_error(&format!(
                        "working-tree status inspection failed: {err}"
                    )));
                    inspection_failed = true;
                }
            }
            CheckoutRefusal::LocalChanges
        }
        SyncRefusal::WrongBranch => {
            match git::run(root, ["status", "--porcelain=v1", "--untracked-files=all"]) {
                Ok(out) => {
                    clean = Some(out.trim().is_empty());
                }
                Err(err) => {
                    tracing::warn!(
                        event = "maintenance_checkout_inspection_failed",
                        project = %project,
                        step = "cleanliness_status",
                        error = %err
                    );
                    failure = Some(redact_error(&format!(
                        "working-tree cleanliness inspection failed: {err}"
                    )));
                    inspection_failed = true;
                }
            }
            if let Some(err) = checked_out_error {
                inspection_failed = true;
                if failure.is_none() {
                    failure = Some(redact_error(&format!(
                        "checked-out branch inspection failed: {err}"
                    )));
                }
            }
            CheckoutRefusal::WrongBranch
        }
        SyncRefusal::Diverged => {
            match (remote_main.as_deref(), local_head.as_deref()) {
                (Some(rm), Some(lh)) => match unique_local_commits(root, rm, lh) {
                    Ok(commits) => {
                        unique_commits = commits;
                    }
                    Err(err) => {
                        tracing::warn!(
                            event = "maintenance_checkout_inspection_failed",
                            project = %project,
                            step = "unique_local_commits",
                            error = %err
                        );
                        failure = Some(redact_error(&format!(
                            "unique local commit inspection failed: {err}"
                        )));
                        inspection_failed = true;
                    }
                },
                _ => {
                    tracing::warn!(
                        event = "maintenance_checkout_inspection_failed",
                        project = %project,
                        step = "unique_local_commits",
                        error = "missing remote_main or local_head for diverged checkout"
                    );
                    failure = Some(
                        "unique local commit inspection failed: missing local or remote head"
                            .to_owned(),
                    );
                    inspection_failed = true;
                }
            }
            CheckoutRefusal::Diverged
        }
        SyncRefusal::FastForwardFailed(detail) => {
            failure = Some(redact_error(detail));
            CheckoutRefusal::FastForwardFailed
        }
    };

    let stuck_state = compute_stuck_state(&StuckStateInput {
        refusal: refusal_kind,
        local_head: local_head.as_deref(),
        checked_out: checked_out.as_deref(),
        changed_paths: &changed_paths,
        remote_holds_changes,
        clean,
        unique_commits: &unique_commits,
        inspection_failed,
    });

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
/// with a non-transient defect. Returns `None` if local canonical branch
/// metadata is unreadable so no branch name is invented.
pub fn observe_checkout_remote_defect(
    project: &ProjectSlug,
    root: &Path,
    error: &SourceError,
) -> Option<UpkeepObservation> {
    let branch = match git::default_branch(root, CANONICAL_REMOTE) {
        Ok(branch) => branch,
        Err(err) => {
            tracing::warn!(
                event = "maintenance_checkout_inspection_failed",
                project = %project,
                step = "default_branch",
                error = %err
            );
            return None;
        }
    };
    let checked_out = match current_branch(root) {
        Ok(branch_name) => branch_name,
        Err(err) => {
            tracing::warn!(
                event = "maintenance_checkout_inspection_failed",
                project = %project,
                step = "current_branch",
                error = %err
            );
            None
        }
    };
    let local_head = match git::run(
        root,
        ["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    ) {
        Ok(sha) => Some(sha),
        Err(err) => {
            tracing::warn!(
                event = "maintenance_checkout_inspection_failed",
                project = %project,
                step = "local_head",
                error = %err
            );
            None
        }
    };
    let failure = redact_error(&error.to_string());
    let stuck_state = compute_stuck_state(&StuckStateInput {
        refusal: CheckoutRefusal::RemoteUnobservable,
        local_head: local_head.as_deref(),
        checked_out: checked_out.as_deref(),
        changed_paths: &[],
        remote_holds_changes: None,
        clean: None,
        unique_commits: &[],
        inspection_failed: false,
    });
    Some(UpkeepObservation::stuck(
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
    ))
}

struct StuckStateInput<'a> {
    refusal: CheckoutRefusal,
    local_head: Option<&'a str>,
    checked_out: Option<&'a str>,
    changed_paths: &'a [String],
    remote_holds_changes: Option<bool>,
    clean: Option<bool>,
    unique_commits: &'a [String],
    inspection_failed: bool,
}

fn compute_stuck_state(input: &StuckStateInput<'_>) -> String {
    let mut parts: Vec<&str> = vec![input.refusal.as_str(), input.local_head.unwrap_or("")];
    if input.inspection_failed {
        parts.push("inspection:failed");
    }
    match input.refusal {
        CheckoutRefusal::LocalChanges => {
            parts.push(match input.remote_holds_changes {
                Some(true) => "remote_holds:true",
                Some(false) => "remote_holds:false",
                None => "remote_holds:unknown",
            });
            for path in input.changed_paths {
                parts.push(path.as_str());
            }
        }
        CheckoutRefusal::WrongBranch => {
            parts.push(input.checked_out.unwrap_or(""));
            parts.push(match input.clean {
                Some(true) => "clean:true",
                Some(false) => "clean:false",
                None => "clean:unknown",
            });
        }
        CheckoutRefusal::Diverged => {
            for commit in input.unique_commits {
                parts.push(commit.as_str());
            }
        }
        CheckoutRefusal::FastForwardFailed | CheckoutRefusal::RemoteUnobservable => {}
    }
    stuck_state_digest(&parts)
}

/// Returns `Ok(Some(branch))` on a branch, `Ok(None)` on detached HEAD (exit
/// status 1), or `Err` when git cannot inspect HEAD.
fn current_branch(root: &Path) -> Result<Option<String>, String> {
    let out = git::run_output(root, ["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map_err(|err| err.to_string())?;
    match out.status.code() {
        Some(0) => {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            Ok((!name.is_empty()).then_some(name))
        }
        Some(1) => Ok(None),
        _ => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            Err(format!("git symbolic-ref exited {}: {stderr}", out.status))
        }
    }
}

fn sorted_changed_paths(entries: &[PorcelainEntry]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for entry in entries {
        set.insert(entry.path.clone());
        if let Some(orig) = &entry.orig_path {
            set.insert(orig.clone());
        }
    }
    set.into_iter().collect()
}

fn remote_holds_all_changes(root: &Path, remote_main: &str, entries: &[PorcelainEntry]) -> bool {
    for entry in entries {
        if !entry.utf8_valid {
            return false;
        }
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
    let Some(local_blob) = local_worktree_blob(root, path) else {
        return false;
    };
    let Some(remote_blob) = remote_tree_blob(root, remote_main, path) else {
        return false;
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
/// (failing closed so non-regular or unreadable entries never claim zero-loss).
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

/// Returns `Some(Some(sha))` when `remote_main` contains `path` as a regular
/// file blob, `Some(None)` when `git ls-tree` succeeds with no entry for
/// `path`, or `None` when Git fails or the entry is non-regular (symlink,
/// tree, submodule).
fn remote_tree_blob(root: &Path, remote_main: &str, path: &str) -> Option<Option<String>> {
    let out = git::run_output(
        root,
        [
            OsStr::new("ls-tree"),
            OsStr::new("-z"),
            OsStr::new(remote_main),
            OsStr::new("--"),
            OsStr::new(path),
        ],
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_ls_tree_blob(&out.stdout, path)
}

fn parse_ls_tree_blob(stdout: &[u8], expected_path: &str) -> Option<Option<String>> {
    if stdout.is_empty() {
        return Some(None);
    }
    let records: Vec<&[u8]> = stdout
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .collect();
    if records.len() != 1 {
        return None;
    }
    let record = std::str::from_utf8(records[0]).ok()?;
    let (meta, entry_path) = record.split_once('\t')?;
    if entry_path != expected_path {
        return None;
    }
    let mut parts = meta.split(' ');
    let mode = parts.next()?;
    let kind = parts.next()?;
    let sha = parts.next()?;
    if parts.next().is_some()
        || kind != "blob"
        || !matches!(mode, "100644" | "100755")
        || sha.is_empty()
    {
        return None;
    }
    Some(Some(sha.to_owned()))
}

/// Returns `Some(Some(sha))` when the index contains `path` at stage 0 as a
/// regular file blob, `Some(None)` when `git ls-files --stage` succeeds with
/// no entry for `path`, or `None` when Git fails, the entry is unmerged
/// (multiple stages or stage != 0), or the mode is non-regular.
fn index_stage_blob(root: &Path, path: &str) -> Option<Option<String>> {
    let out = git::run_output(
        root,
        [
            OsStr::new("ls-files"),
            OsStr::new("--stage"),
            OsStr::new("-z"),
            OsStr::new("--"),
            OsStr::new(path),
        ],
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_ls_files_stage_blob(&out.stdout, path)
}

fn parse_ls_files_stage_blob(stdout: &[u8], expected_path: &str) -> Option<Option<String>> {
    if stdout.is_empty() {
        return Some(None);
    }
    let records: Vec<&[u8]> = stdout
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .collect();
    if records.len() != 1 {
        return None;
    }
    let record = std::str::from_utf8(records[0]).ok()?;
    let (meta, entry_path) = record.split_once('\t')?;
    if entry_path != expected_path {
        return None;
    }
    let mut parts = meta.split(' ');
    let mode = parts.next()?;
    let sha = parts.next()?;
    let stage = parts.next()?;
    if parts.next().is_some()
        || stage != "0"
        || !matches!(mode, "100644" | "100755")
        || sha.is_empty()
    {
        return None;
    }
    Some(Some(sha.to_owned()))
}

/// Returns local commits in `local_head` whose patch is NOT already applied on
/// `remote_main` (`git cherry <remote_main> <local_head>`, `+ ` entries), or
/// `Err` if `git cherry` fails.
fn unique_local_commits(
    root: &Path,
    remote_main: &str,
    local_head: &str,
) -> Result<Vec<String>, String> {
    let output =
        git::run(root, ["cherry", remote_main, local_head]).map_err(|err| err.to_string())?;
    let mut commits: Vec<String> = output
        .lines()
        .filter_map(|line| line.strip_prefix("+ "))
        .map(|sha| sha.trim().to_owned())
        .collect();
    commits.sort();
    Ok(commits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stuck_state_for(
        refusal: CheckoutRefusal,
        local_head: Option<&str>,
        checked_out: Option<&str>,
        changed_paths: &[String],
        remote_holds_changes: Option<bool>,
        clean: Option<bool>,
        unique_commits: &[String],
    ) -> String {
        compute_stuck_state(&StuckStateInput {
            refusal,
            local_head,
            checked_out,
            changed_paths,
            remote_holds_changes,
            clean,
            unique_commits,
            inspection_failed: false,
        })
    }

    #[test]
    fn checkout_stuck_state_ignores_unrelated_remote_main_and_failure_text() {
        let paths = vec!["instrukt.yaml".to_owned()];
        let before = stuck_state_for(
            CheckoutRefusal::LocalChanges,
            Some("aaaa"),
            Some("main"),
            &paths,
            Some(false),
            None,
            &[],
        );
        // Same local_head, same paths, same remote_holds_changes -> identical digest
        let same = stuck_state_for(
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
        let superseded = stuck_state_for(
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
        let div_a = stuck_state_for(
            CheckoutRefusal::Diverged,
            Some("aaaa"),
            Some("main"),
            &[],
            None,
            None,
            &["1111".into()],
        );
        let div_cleared_patch = stuck_state_for(
            CheckoutRefusal::Diverged,
            Some("aaaa"),
            Some("main"),
            &[],
            None,
            None,
            &[],
        );
        assert_ne!(div_a, div_cleared_patch);

        // Failed inspection produces a distinct stuck_state from a verified empty unique_commits.
        let div_failed = compute_stuck_state(&StuckStateInput {
            refusal: CheckoutRefusal::Diverged,
            local_head: Some("aaaa"),
            checked_out: Some("main"),
            changed_paths: &[],
            remote_holds_changes: None,
            clean: None,
            unique_commits: &[],
            inspection_failed: true,
        });
        assert_ne!(div_cleared_patch, div_failed);

        // WrongBranch digest changes when dirty/clean flips or checked_out branch changes.
        let wb_clean = stuck_state_for(
            CheckoutRefusal::WrongBranch,
            Some("aaaa"),
            Some("feature/a"),
            &[],
            None,
            Some(true),
            &[],
        );
        let wb_dirty = stuck_state_for(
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
        let status = crate::sources::parse_porcelain_z(raw);
        assert!(!status.has_malformed_record);
        let paths = sorted_changed_paths(&status.entries);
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

    #[test]
    fn parse_ls_tree_blob_distinguishes_absent_regular_and_non_regular() {
        assert_eq!(parse_ls_tree_blob(b"", "a.txt"), Some(None));
        assert_eq!(
            parse_ls_tree_blob(b"100644 blob abcdef\ta.txt\0", "a.txt"),
            Some(Some("abcdef".to_owned()))
        );
        // Symlink mode (120000) fails closed as None.
        assert_eq!(
            parse_ls_tree_blob(b"120000 blob abcdef\ta.txt\0", "a.txt"),
            None
        );
        // Submodule/tree fails closed as None.
        assert_eq!(
            parse_ls_tree_blob(b"040000 tree abcdef\ta.txt\0", "a.txt"),
            None
        );
    }

    #[test]
    fn parse_ls_files_stage_blob_rejects_unmerged_conflicts_and_symlinks() {
        assert_eq!(parse_ls_files_stage_blob(b"", "a.txt"), Some(None));
        assert_eq!(
            parse_ls_files_stage_blob(b"100755 abcdef 0\ta.txt\0", "a.txt"),
            Some(Some("abcdef".to_owned()))
        );
        // Unmerged conflict (multiple stages or stage != 0) fails closed as None.
        assert_eq!(
            parse_ls_files_stage_blob(b"100644 aaa 1\ta.txt\x00100644 bbb 2\ta.txt\0", "a.txt"),
            None
        );
        assert_eq!(
            parse_ls_files_stage_blob(b"120000 abcdef 0\ta.txt\0", "a.txt"),
            None
        );
    }
}
