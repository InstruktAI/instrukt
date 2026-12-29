//! Work's part in worktree reclamation (`project/instrukt/spec/domain/work`,
//! "Work → runner (worktree reclamation)").
//!
//! A section of the work record in which no role attempt opens on a todo's
//! worktree: opening an attempt is a write under the same writer lock, so
//! inside the section none can. The runner is admitted to it only while no
//! role attempt is open; a session the assignment binds, while no other
//! session holds the worktree, so its own open attempt does not refuse it.
//! The guard reads the record, never the caller's rank
//! (`general/principle/trust-and-guardrails`).
//!
//! The release of a delivered todo's worktree and work branch
//! (`project/instrukt/spec/feature/work/todos`, "Parking, withdrawal and
//! delivery"), through the sequence withdrawal uses for a worktree: checked
//! at its path, moved aside with `git worktree move`, checked again, then
//! removed with `git worktree remove` or moved back. While it is aside it is
//! detached from the work branch, which a conversation that continues can then
//! check out at the worktree's path. It records no intent
//! and writes no marker: git shows of the worktree and of each branch
//! whether it is still there, so a release that stopped part-way is
//! continued by the next from what git shows. One release runs at a time on
//! a computer, under the delivered-release lock taken without waiting.

use std::path::{Path, PathBuf};

use instrukt_core::fsx::LockGuard;
use instrukt_core::git::{
    self, MoveAsideKeep, MoveRemoveOutcome, OriginBranchOutcome, WorktreeMoveError,
};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::interfaces::{
    DeliveredKeepKind, DeliveredKept, DeliveredRelease, DeliveredRemains, DeliveredResource,
    ProjectRef, SectionAdmission, SectionOutcome, TodoWorkspaceOwnership, TodoWorktree,
    WorkInterfaceError, WorktreeHolder, WorktreeReclamation, WorktreeStanding,
};

use super::_error::WorkError;
use super::_model::{Binding, TodoId, TodoRecord};
use super::_store::Store;
use super::_worktrees::{self, Kept, Worktree, ref_tip, worktrees};
use super::Work;
use crate::evidence::StampFact;

/// The prefix of a delivered release's staging location beside a worktree.
const STAGING_PREFIX: &str = ".instrukt-dr-";

/// The remote work branches are published to.
const REMOTE: &str = "origin";

impl WorktreeReclamation for Work {
    fn attempt_free(
        &self,
        project: &ProjectRef,
        todo: &TodoId,
        admission: &SectionAdmission,
        action: &mut dyn FnMut(),
    ) -> Result<SectionOutcome, WorkInterfaceError> {
        Ok(
            Store::new(self.home(), &project.slug).hold_record(todo, |record| {
                let Some(record) = record else {
                    return SectionOutcome::NotRecorded;
                };
                match refusal(record, admission) {
                    Some(refused) => refused,
                    None => {
                        action();
                        SectionOutcome::Ran
                    }
                }
            })?,
        )
    }

    fn release_delivered(
        &self,
        project: &ProjectRef,
        delivered: &TodoWorktree,
    ) -> Result<DeliveredRelease, WorkInterfaceError> {
        let WorktreeStanding::Delivered(remains) = delivered.standing else {
            return Err(WorkError::refused(format!(
                "{} is not a delivered todo's worktree",
                delivered.todo
            ))
            .into());
        };
        let todo = &delivered.identity;
        let Some(_lock) = LockGuard::try_acquire(&self.home().worktree_release_lock_file())
            .map_err(WorkError::from)?
        else {
            return Ok(DeliveredRelease::Busy);
        };
        let store = Store::new(self.home(), &project.slug);
        let record = store
            .reclaimable_delivered(todo)?
            .map(|item| item.record)
            .ok_or_else(|| WorkError::refused(format!("{todo} is not a delivered todo here")))?;
        let mut release = Release {
            root: &project.root,
            store: &store,
            record: &record,
            attributed: delivered.worktree.clone(),
            branch: delivered.branch.clone(),
            remains,
            released: Vec::new(),
            kept: Vec::new(),
        };
        // The worktree goes first: while it stays, so does its branch.
        if release.worktree()? {
            super::_handover::forget(&project.root, REMOTE, todo)?;
            release.branches()?;
        }
        Ok(DeliveredRelease::Done {
            released: release.released,
            kept: release.kept,
        })
    }

    fn holds(&self, project: &ProjectRef, todo: &TodoId) -> Result<bool, WorkInterfaceError> {
        Ok(Store::new(self.home(), &project.slug).item(todo)?.is_some())
    }
}

impl TodoWorkspaceOwnership for Work {
    fn owns_worktree(
        &self,
        project: &ProjectSlug,
        worktree: &Path,
    ) -> Result<bool, WorkInterfaceError> {
        Ok(Store::new(self.home(), project).owns_worktree(worktree)?)
    }

    fn owns_branch(&self, project: &ProjectSlug, branch: &str) -> Result<bool, WorkInterfaceError> {
        Ok(Store::new(self.home(), project).owns_branch(branch)?)
    }
}

/// One delivered release in progress: what it released and what stays.
struct Release<'a> {
    root: &'a Path,
    store: &'a Store,
    record: &'a TodoRecord,
    /// The worktree workflow attributes to the todo: at a path its
    /// bindings recorded.
    attributed: Option<PathBuf>,
    /// The work branch workflow attributes to the todo; `None` when a live
    /// todo holds that name.
    branch: Option<String>,
    /// What git listed of the todo when workflow answered.
    remains: DeliveredRemains,
    released: Vec<DeliveredResource>,
    kept: Vec<(DeliveredResource, DeliveredKept)>,
}

impl Release<'_> {
    fn keep(
        &mut self,
        resource: DeliveredResource,
        kind: DeliveredKeepKind,
        detail: impl Into<String>,
    ) {
        self.kept.push((
            resource,
            DeliveredKept {
                kind,
                detail: detail.into(),
            },
        ));
    }

    /// The todo's worktree as git lists it: at the staging location of a path
    /// its bindings recorded, where an earlier release moved it, else at the
    /// path workflow attributes to it, which may by then hold a recreated one.
    /// The primary checkout and a worktree git reports prunable are never it.
    /// With the original path it was released from.
    fn locate(&self) -> Result<Option<(Worktree, PathBuf)>, WorkError> {
        let id = &self.record.id;
        let listed = worktrees(self.root)?;
        let at = |path: &Path| {
            listed
                .iter()
                .skip(1)
                .find(|worktree| !worktree.prunable && worktree.path == path)
                .cloned()
        };
        let staged = self
            .record
            .bindings
            .iter()
            .filter_map(|binding| binding.worktree.as_ref())
            .find_map(|path| {
                let staging = _worktrees::staging_path(path, STAGING_PREFIX, id)?;
                Some((at(&staging)?, path.clone()))
            });
        Ok(staged.or_else(|| {
            let path = self.attributed.as_ref()?;
            Some((at(path)?, path.clone()))
        }))
    }

    /// Why `worktree` is no longer the todo's: it does not have the work
    /// branch workflow attributes to the todo checked out. One a release
    /// `staged` may be detached from it, within the head handed to integration.
    fn not_ours(
        &self,
        worktree: &Worktree,
        staged: bool,
    ) -> Result<Option<DeliveredKept>, WorkError> {
        let detail = match (&self.branch, &worktree.branch, &worktree.head) {
            (Some(branch), Some(checked_out), _) if branch == checked_out => return Ok(None),
            (Some(branch), Some(checked_out), _) => {
                format!("it has {checked_out} checked out, not the work branch {branch}")
            }
            (Some(_), None, Some(head)) if staged => {
                match self.beyond(head, handed_head(self.record))? {
                    Some(cause) => cause,
                    None => return Ok(None),
                }
            }
            (Some(branch), None, _) => {
                format!("it is detached, not on the work branch {branch}")
            }
            (None, _, _) => "no work branch is attributed to the todo".to_owned(),
        };
        Ok(Some(DeliveredKept {
            kind: DeliveredKeepKind::NotOurs,
            detail,
        }))
    }

    /// Why the worktree must stay where it is now; `None` when it may go.
    fn held(&self, worktree: &Worktree) -> Result<Option<DeliveredKept>, WorkError> {
        match _worktrees::kept(worktree)? {
            Some(Kept::Locked(reason)) if reason.is_empty() => {
                return Ok(Some(DeliveredKept {
                    kind: DeliveredKeepKind::Locked,
                    detail: "it is locked".to_owned(),
                }));
            }
            Some(Kept::Locked(reason)) => {
                return Ok(Some(DeliveredKept {
                    kind: DeliveredKeepKind::Locked,
                    detail: format!("it is locked ({reason})"),
                }));
            }
            Some(Kept::Uncommitted) => {
                return Ok(Some(DeliveredKept {
                    kind: DeliveredKeepKind::Uncommitted,
                    detail: "it holds uncommitted changes".to_owned(),
                }));
            }
            None => {}
        }
        let open = self.store.item(&self.record.id)?.and_then(|item| {
            item.record
                .bindings
                .iter()
                .find(|binding| binding.is_open_role_attempt())
                .map(holder)
        });
        Ok(open.map(|holder| DeliveredKept {
            kind: DeliveredKeepKind::OpenAttempt,
            detail: format!("{holder} is open on it"),
        }))
    }

    /// Releases the worktree, first moving it aside to its staging
    /// location, unless an earlier release left it there already. Whether
    /// git no longer lists it.
    fn worktree(&mut self) -> Result<bool, WorkError> {
        let Some((found, original)) = self.locate()? else {
            return Ok(true);
        };
        let resource = DeliveredResource::Worktree(original.clone());
        let Some(staging) = _worktrees::staging_path(&original, STAGING_PREFIX, &self.record.id)
        else {
            self.keep(
                resource,
                DeliveredKeepKind::TransientFailure,
                "it has no directory beside it to be released from",
            );
            return Ok(false);
        };
        let already_staged = found.path != original;
        if let Some(cause) = self.not_ours(&found, already_staged)? {
            self.keep(resource, cause.kind, cause.detail);
            return Ok(false);
        }
        if !already_staged && let Some(cause) = self.held(&found)? {
            self.keep(resource, cause.kind, cause.detail);
            return Ok(false);
        }
        let unchecked = |error: WorkError| DeliveredKept {
            kind: DeliveredKeepKind::TransientFailure,
            detail: format!("it could not be checked again: {error}"),
        };
        let outcome = git::move_aside_and_remove(
            self.root,
            &original,
            &staging,
            self.branch.as_deref(),
            already_staged,
            |staged| {
                let cause = match self.not_ours(staged, already_staged).map_err(unchecked)? {
                    Some(cause) => Some(cause),
                    None => self.held(staged).map_err(unchecked)?,
                };
                cause.map_or(Ok(()), Err)
            },
        )
        .map_err(|error| match error {
            WorktreeMoveError::Io { path, source } => WorkError::Io { path, source },
            WorktreeMoveError::Git(error) => WorkError::from(error),
        })?;
        match outcome {
            MoveRemoveOutcome::Removed => {
                self.released.push(resource);
                Ok(true)
            }
            MoveRemoveOutcome::Kept {
                cause,
                restore_note,
            } => {
                let detail = match &restore_note {
                    Some(note) => format!("{cause}{note}"),
                    None => cause.to_string(),
                };
                let kind = match cause {
                    MoveAsideKeep::Recheck(kept) => kept.kind,
                    MoveAsideKeep::StagingOccupied(_)
                    | MoveAsideKeep::WorktreeListFailed(_)
                    | MoveAsideKeep::StagingMissing
                    | MoveAsideKeep::BranchNotFreed(_)
                    | MoveAsideKeep::CommitChanged
                    | MoveAsideKeep::RemoveFailed(_) => DeliveredKeepKind::TransientFailure,
                };
                self.keep(resource, kind, detail);
                Ok(false)
            }
        }
    }

    /// Deletes the work branch locally and on origin, each only where it
    /// holds no commit beyond the head the todo handed to integration.
    fn branches(&mut self) -> Result<(), WorkError> {
        let Some(branch) = self.branch.clone() else {
            return Ok(());
        };
        let handed = handed_head(self.record);
        let local = DeliveredResource::LocalBranch(branch.clone());
        let listed_local = if self.remains.local_branch {
            ref_tip(self.root, &format!("refs/heads/{branch}"))?
        } else {
            None
        };
        if let Some(tip) = listed_local {
            match worktrees(self.root)?
                .iter()
                .find(|listed| listed.branch.as_deref() == Some(branch.as_str()))
            {
                Some(listed) => {
                    let at = listed.path.display().to_string();
                    self.keep(
                        local,
                        DeliveredKeepKind::BranchCheckedOut,
                        format!("it is checked out in {at}"),
                    );
                }
                None => match self.beyond(&tip, handed)? {
                    Some(cause) => self.keep(local, DeliveredKeepKind::BranchAdvanced, cause),
                    None => match git::delete_local_branch_cas(self.root, &branch, &tip) {
                        Ok(()) => self.released.push(local),
                        Err(error) => self.keep(
                            local,
                            DeliveredKeepKind::TransientFailure,
                            error.to_string(),
                        ),
                    },
                },
            }
        }
        let origin = DeliveredResource::OriginBranch(branch.clone());
        let tracking = format!("refs/remotes/{REMOTE}/{branch}");
        let listed_origin = if self.remains.origin_branch {
            ref_tip(self.root, &tracking)?
        } else {
            None
        };
        if listed_origin.is_none() {
            return Ok(());
        }
        let Some(handed) = handed else {
            self.keep(
                origin,
                DeliveredKeepKind::BranchAdvanced,
                "the record names no head handed to integration",
            );
            return Ok(());
        };
        match git::delete_origin_branch_safe(self.root, REMOTE, &branch, handed) {
            OriginBranchOutcome::Removed | OriginBranchOutcome::AlreadyAbsent => {
                self.released.push(origin);
            }
            OriginBranchOutcome::Advanced => {
                self.keep(
                    origin,
                    DeliveredKeepKind::BranchAdvanced,
                    format!("it holds commits beyond {handed}, the head handed to integration"),
                );
            }
            OriginBranchOutcome::TransientError(cause) => {
                self.keep(origin, DeliveredKeepKind::TransientFailure, cause);
            }
        }
        Ok(())
    }

    /// Why the branch at `tip` must stay: it holds a commit beyond the head
    /// handed to integration, or there is no such head to compare with.
    fn beyond(
        &self,
        tip: &CommitSha,
        handed: Option<&CommitSha>,
    ) -> Result<Option<String>, WorkError> {
        let Some(handed) = handed else {
            return Ok(Some(
                "the record names no head handed to integration".to_owned(),
            ));
        };
        let within = git::answers(
            self.root,
            ["merge-base", "--is-ancestor", tip.as_str(), handed.as_str()],
        )?;
        Ok((!within)
            .then(|| format!("it holds commits beyond {handed}, the head handed to integration")))
    }
}

/// The head the todo handed to integration: its latest finalized hand-off,
/// else its delivered commit.
fn handed_head(record: &TodoRecord) -> Option<&CommitSha> {
    record
        .stamps
        .iter()
        .rev()
        .find_map(|stamp| match &stamp.fact {
            StampFact::FinalizeReady { commit } => Some(commit),
            _ => None,
        })
        .or(record.delivery.as_ref().map(|delivery| &delivery.commit))
}

/// Why `admission` admits no section on `record`'s worktree; `None` when it
/// admits one. The runner is refused while any role attempt is open there
/// or the record moved past the revision it observed; a session is refused
/// only while another session holds the worktree: a role attempt open there
/// that is not its own, or, with none open, a claim it does not hold.
fn refusal(record: &TodoRecord, admission: &SectionAdmission) -> Option<SectionOutcome> {
    let mut open = record
        .bindings
        .iter()
        .filter(|binding| binding.is_open_role_attempt());
    match admission {
        SectionAdmission::Runner { revision } => match open.next() {
            Some(binding) => Some(SectionOutcome::Held(holder(binding))),
            None => (record.revision != *revision).then_some(SectionOutcome::RecordChanged),
        },
        SectionAdmission::Session(caller) => {
            let open: Vec<&Binding> = open.collect();
            if let Some(other) = open
                .iter()
                .find(|binding| binding.session.as_ref() != Some(caller))
            {
                return Some(SectionOutcome::Held(holder(other)));
            }
            match &record.claim {
                Some(claim) if open.is_empty() && claim.session.as_ref() != Some(caller) => {
                    Some(SectionOutcome::Held(WorktreeHolder::Claim {
                        session: claim.session.clone(),
                    }))
                }
                _ => None,
            }
        }
    }
}

fn holder(binding: &Binding) -> WorktreeHolder {
    WorktreeHolder::Attempt {
        role: binding.role.clone(),
        attempt: binding.attempt.number,
        session: binding.session.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::home::Home;
    use instrukt_core::state_db::StateDb;

    #[test]
    fn ownership_reads_false_without_creating_missing_database()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo")?;
        let store = Store::new(&home, &project);

        assert!(!store.owns_worktree(Path::new("/tmp/absent"))?);
        assert!(!store.owns_branch("fix/absent")?);
        assert!(!home.state_db_file().exists());
        assert!(!home.writer_lock_file().exists());
        Ok(())
    }

    #[test]
    fn ownership_matches_canonical_worktrees_and_branches_for_owning_statuses_only()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let real_root = dir.path().join("real-wts");
        std::fs::create_dir_all(&real_root)?;
        let alias_root = dir.path().join("alias-wts");
        std::os::unix::fs::symlink(&real_root, &alias_root)?;

        let active_wt = real_root.join("active-wt");
        let iceboxed_wt = real_root.join("iceboxed-wt");
        let delivered_wt = real_root.join("delivered-wt");
        let removed_wt = real_root.join("removed-wt");
        let holder_wt = real_root.join("holder-wt");
        for wt in [
            &active_wt,
            &iceboxed_wt,
            &delivered_wt,
            &removed_wt,
            &holder_wt,
        ] {
            std::fs::create_dir_all(wt)?;
        }

        let mut db = StateDb::open(&home)?;
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            let rows = [
                ("t-active", "demo", "active", Some("active/work"), &active_wt, Some("active/binding")),
                ("t-iceboxed", "demo", "iceboxed", Some("iceboxed/work"), &iceboxed_wt, None),
                ("t-delivered", "demo", "delivered", Some("delivered/work"), &delivered_wt, None),
                ("t-removed", "demo", "removed", Some("removed/work"), &removed_wt, Some("removed/binding")),
                ("t-holder", "demo", "structural_holder", Some("holder/work"), &holder_wt, Some("holder/binding")),
            ];
            for (id, project, status, todo_branch, wt, binding_branch) in rows {
                tx.execute(
                    "INSERT INTO todos(id, project, slug, kind, status, created_at, created_by, revision, catch_up, branch, sequence)
                     VALUES (?1, ?2, ?1, 'feature', ?3, '2030-01-01T00:00:00Z', 'person:test', 1, 'coalesce', ?4, 0)",
                    instrukt_core::state_db::rusqlite::params![id, project, status, todo_branch],
                )
                .map_err(instrukt_core::state_db::StateDbError::sqlite(&home.state_db_file()))?;
                tx.execute(
                    "INSERT INTO session_bindings(todo_id, role, attempt, runtime, semantic_key, session, worktree, branch, evidence)
                     VALUES (?1, 'builder', 1, 't3', ?2, ?2, ?3, ?4, '{}')",
                    instrukt_core::state_db::rusqlite::params![
                        id,
                        format!("key-{id}"),
                        wt.to_string_lossy().as_ref(),
                        binding_branch,
                    ],
                )
                .map_err(instrukt_core::state_db::StateDbError::sqlite(&home.state_db_file()))?;
            }
            Ok(())
        })?;
        drop(db);

        let demo = ProjectSlug::parse("demo")?;
        let other = ProjectSlug::parse("other")?;
        let store = Store::new(&home, &demo);
        let other_store = Store::new(&home, &other);

        // Owning statuses match canonically via symlinked alias and direct path.
        assert!(store.owns_worktree(&alias_root.join("active-wt"))?);
        assert!(store.owns_worktree(&alias_root.join("iceboxed-wt"))?);
        assert!(store.owns_worktree(&alias_root.join("delivered-wt"))?);
        // Non-owning statuses and other projects are excluded.
        assert!(!store.owns_worktree(&alias_root.join("removed-wt"))?);
        assert!(!store.owns_worktree(&alias_root.join("holder-wt"))?);
        assert!(!other_store.owns_worktree(&alias_root.join("active-wt"))?);

        // Branches match both `todos.branch` and `session_bindings.branch` for owning statuses only.
        assert!(store.owns_branch("active/work")?);
        assert!(store.owns_branch("active/binding")?);
        assert!(store.owns_branch("iceboxed/work")?);
        assert!(store.owns_branch("delivered/work")?);
        assert!(!store.owns_branch("removed/work")?);
        assert!(!store.owns_branch("removed/binding")?);
        assert!(!store.owns_branch("holder/work")?);
        assert!(!store.owns_branch("holder/binding")?);
        assert!(!other_store.owns_branch("active/work")?);
        Ok(())
    }
}
