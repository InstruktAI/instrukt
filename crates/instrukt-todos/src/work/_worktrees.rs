//! Thin work-domain adapter over `instrukt_core::git` worktree primitives.

use std::path::{Path, PathBuf};

use instrukt_core::git;
use instrukt_core::ids::CommitSha;

pub(super) use instrukt_core::git::{
    Worktree, WorktreeKept as Kept, path_exists as exists, worktree_kept as kept, worktrees,
};

use super::_error::WorkError;
use super::_model::TodoId;

/// What a worktree has checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Checkout {
    Branch(String),
    Detached(CommitSha),
}

/// What `worktree` has checked out: its branch, else the commit it is detached at.
pub(super) fn checkout(worktree: &Worktree) -> Option<Checkout> {
    match (&worktree.branch, &worktree.head) {
        (Some(branch), _) => Some(Checkout::Branch(branch.clone())),
        (None, Some(head)) => Some(Checkout::Detached(head.clone())),
        (None, None) => None,
    }
}

/// Deterministic staging location beside `path` keyed by `todo`.
pub(super) fn staging_path(path: &Path, prefix: &str, todo: &TodoId) -> Option<PathBuf> {
    git::staging_path(path, prefix, todo.as_str())
}

/// The commit ref `reference` points at, mapped to `WorkError`.
pub(super) fn ref_tip(root: &Path, reference: &str) -> Result<Option<CommitSha>, WorkError> {
    Ok(git::ref_tip(root, reference)?)
}
