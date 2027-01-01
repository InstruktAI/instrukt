//! The `instrukt todo` record operations (`todos`, `dependencies-and-holds`,
//! `stamps`, `approvals`, `github-record` "Artifacts and stamps"). Each
//! opens a local session, validates the whole resulting record before it
//! commits, and leaves reflection pending for the runner.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use instrukt_core::config::{AutostartConfig, AutostartPhase, Configuration};
use instrukt_core::ids::{CommitSha, RoleName, TodoSlug};
use instrukt_core::machine;
use instrukt_core::publication::EvalFingerprint;
use instrukt_core::{git, github};
use instrukt_runner::events::{Event, EventLog};
use instrukt_runner::interfaces::{AssignmentKind, CatchUp, ProjectRef, TaskSchedule, TodoKind};

use super::_attempts;
use super::_diff::{DiffLine, diff_lines};
use super::_error::WorkError;
use super::_model::{
    Artifact, Delivery, ReleasedHold, SCHEMA, TodoAddress, TodoId, TodoRecord, TodoRef, Version,
    digest_of, valid_artifact_name,
};
use super::_remote::RemoteOperation;
use super::_session::{ReflectionStatus, Session, exact_local, find_in, past_recovery, status_of};
use super::_stamps::{self, StampInputs, StampRequest};
use super::_store::{LocalItem, Store};
use super::_withdrawal::{
    WorktreeReleaseLock, delete_released_branch, release_worktrees_and_prepare_branch,
};
use super::Work;
use crate::evidence::{
    Actor, ArtifactHistory, ArtifactName, ArtifactVersion, ContentDigest, DependencyDigest,
    HoldRecord, HoldSource, ModelIdentity, ModelProvenance, StampFact, StampRecord, TodoStatus,
    Upstream, VerificationDisposition, artifact_names, upstream_of,
};

/// A manual dispatch hold with its required causal reason and person-wait
/// statement (`dependencies-and-holds`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ManualHold {
    pub reason: String,
    pub needs_human: bool,
}

/// `instrukt todo create`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreateRequest {
    pub slug: TodoSlug,
    pub content: String,
    pub kind: TodoKind,
    pub icebox: bool,
    pub after: Vec<TodoSlug>,
    pub group: Option<TodoSlug>,
    pub schedule: Option<TaskSchedule>,
    pub catch_up: Option<CatchUp>,
    pub human_involved: Option<bool>,
    /// A manual dispatch hold committed with the todo.
    pub hold: Option<ManualHold>,
}

/// `instrukt todo update`: every given change, applied together.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UpdateRequest {
    pub slug: Option<TodoSlug>,
    pub kind: Option<TodoKind>,
    /// `Some(None)` clears the schedule.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "given")]
    pub schedule: Option<Option<TaskSchedule>>,
    /// `Some(None)` leaves the group.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "given")]
    pub group: Option<Option<TodoSlug>>,
    /// Replaces the whole prerequisite set; empty clears it.
    pub after: Option<Vec<TodoSlug>>,
    pub hold: Option<ManualHold>,
    /// Updates `needs_human` on an existing hold in place without releasing or
    /// re-placing the hold.
    pub hold_needs_human: Option<bool>,
    pub release: bool,
    pub unclaim: bool,
    /// Permits permanent orphan-artifact handling during a kind migration.
    pub force: bool,
}

/// A field that is present, whose own value may be none.
fn given<'de, T, D>(value: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    serde::Deserialize::deserialize(value).map(Some)
}

/// A listing selection; the active set is the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Selection {
    #[default]
    Active,
    Iceboxed,
    Removed,
    Delivered,
}

/// Optional caller role and session-presence override passed to
/// [`Work::stamp_with`].
#[derive(Default)]
pub struct StampOptions<'a> {
    pub caller_role: Option<&'a RoleName>,
    pub presence: Option<&'a dyn instrukt_runner::review::SessionPresence>,
}

/// A change's result and where its reflection stands.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Outcome<T> {
    pub value: T,
    pub reflection: ReflectionStatus,
    /// Documentation files the change rewrote in the working tree (a
    /// group parent's pending documentation moving to its first child),
    /// repository-relative, for the caller to commit.
    pub docs_changed: Vec<std::path::PathBuf>,
}

/// What `instrukt todo update` changed, with the warnings it raised.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UpdateReport {
    pub record: TodoRecord,
    pub warnings: Vec<String>,
}

/// A todo as `instrukt todo show` presents it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TodoView {
    pub record: TodoRecord,
    /// The record status — active, iceboxed, held, delivered or withdrawn —
    /// exactly as reflection writes it to GitHub.
    pub record_status: String,
    /// Where the todo's reflection stands.
    pub reflection: ReflectionStatus,
    pub issue: Option<u64>,
    pub pull: Option<u64>,
    pub prerequisites: Vec<PrerequisiteView>,
    /// Prerequisites expanded through structural holders, matching
    /// `WorkEvidence::evidence` so `todo show` derives the same ledger as
    /// `todo work`.
    pub expanded_prerequisites: Vec<crate::evidence::Prerequisite>,
    /// A structural holder's children.
    pub children: Vec<TodoRef>,
}

/// A todo as `instrukt todo show` presents it, with its ledger.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ShownTodo {
    pub view: TodoView,
    /// `Err` with the reason when the ledger cannot be read.
    pub ledger: Result<crate::workflow::TodoLedger, String>,
    /// The name of the other computer it runs on.
    pub runs_on: Option<String>,
}

/// One prerequisite with the status this computer knows of it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PrerequisiteView {
    pub slug: TodoSlug,
    pub status: Option<TodoStatus>,
}

/// The project's work records available to evaluation.
#[derive(Debug, Clone)]
pub struct RecordedWork {
    pub records: Vec<TodoRecord>,
}

/// `instrukt todo list`: read from the state database alone.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Listing {
    pub entries: Vec<ListEntry>,
    /// Whether this computer records a GitHub project board for the listed
    /// project (presence only, never the board address). Populated for active
    /// listings so CLI rendering can include the conditional sorting reference.
    pub has_board: bool,
}

/// Workflow-derived phase surfaced on each listed todo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListPhase {
    NotStarted,
    Preparation,
    Work,
}

impl ListPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotStarted => "not started",
            Self::Preparation => "preparation",
            Self::Work => "work",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ListEntry {
    pub record: TodoRecord,
    pub reflection: ReflectionStatus,
    /// Every prerequisite delivered.
    pub ready: bool,
    /// The computer the todo's claim names when that is not this one.
    pub claimed_on: Option<instrukt_core::machine::MachineId>,
    /// Workflow-derived lifecycle phase (`not started`, `preparation`, or `work`).
    pub phase: ListPhase,
    /// The name of the other computer it runs on.
    pub runs_on: Option<String>,
}

impl Work {
    pub fn create(
        &self,
        project: &ProjectRef,
        request: CreateRequest,
    ) -> Result<Outcome<TodoRecord>, WorkError> {
        if let Some(home) = self.list_elsewhere(project)? {
            return home.create(request);
        }
        self.admit_first_todo(&project.slug)?;
        self.admit_new_list(&project.slug)?;
        let mut s = Session::open(self, project)?;
        if request.content.trim().is_empty() {
            return Err(WorkError::refused(
                "a todo records substantive intent; the content is empty",
            ));
        }
        if request.kind != TodoKind::Task
            && (request.schedule.is_some() || request.catch_up.is_some())
        {
            return Err(WorkError::refused(
                "a schedule and catch-up policy belong to a task; this todo is not one",
            ));
        }
        if request.icebox && request.hold.is_some() {
            return Err(WorkError::refused(
                "a todo cannot be created with both an icebox status and a dispatch hold",
            ));
        }
        ensure_slug_free(&mut s, &request.slug, None)?;
        let actor = s.actor()?;
        let hold = request
            .hold
            .as_ref()
            .map(|hold| manual_hold(hold, &actor, s.now))
            .transpose()?;
        let after = resolve_refs(&mut s, &request.after)?;
        if request.after.contains(&request.slug) {
            return Err(WorkError::refused("a todo cannot depend on itself"));
        }
        let group = match &request.group {
            Some(parent) => Some(
                s.live_ref(parent)
                    .map(|r| r.reference())
                    .ok_or_else(|| unknown(&s, parent))?,
            ),
            None => None,
        };
        let hex = machine::random_hex(16).map_err(|source| WorkError::Io {
            path: "/dev/urandom".into(),
            source,
        })?;
        let id = TodoId::parse(&hex)
            .ok_or_else(|| WorkError::refused("a fresh todo identity was not 32 hex digits"))?;
        let now = s.now;
        let content = request.content.clone();
        let record = TodoRecord {
            schema: SCHEMA,
            id,
            project: project.slug.clone(),
            slug: request.slug.clone(),
            prior_slugs: Vec::new(),
            kind: request.kind,
            status: if request.icebox {
                TodoStatus::Iceboxed
            } else {
                TodoStatus::Active
            },
            created: now,
            created_by: actor.clone(),
            human_involved: request.human_involved,
            revision: 0,
            sequence: 1,
            artifacts: vec![Artifact {
                name: ArtifactName::new(artifact_names::INPUT),
                address: None,
                versions: vec![Version {
                    digest: digest_of(&content),
                    writer: actor.clone(),
                    created: now,
                    derived_from: Vec::new(),
                    sequence: 1,
                    grounding: Default::default(),
                    remote: None,
                    content: Some(content),
                }],
            }],
            stamps: Vec::new(),
            claim: None,
            bindings: Vec::new(),
            hold,
            hold_history: Vec::new(),
            label_actions: Vec::new(),
            after,
            group: None,
            schedule: request.schedule.clone(),
            catch_up: request.catch_up.unwrap_or_default(),
            branch: None,
            delivery: None,
            removal: None,
        };
        // The todo created is the command's target, whatever todo its
        // checks entered first: a refusal of a change to its group or a
        // prerequisite sends the caller back to creating it.
        s.set_target(&record.id);
        let index = s.commit("created", |s| {
            s.items.push(super::_store::LocalItem {
                record,
                reflection: Default::default(),
            });
            let index = s.items.len() - 1;
            if let Some(parent) = &group {
                join_group(s, index, parent, &actor)?;
            }
            check_prerequisites(s, index)?;
            Ok(index)
        })?;
        self.keep_list_here(&project.slug);
        Ok(Outcome {
            value: s.items[index].record.clone(),
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }

    /// The todo `address` names: a plain slug is the live item;
    /// `<slug>@<identity-prefix>` an exact entry, retained ones included.
    /// Reads only this computer's local record without contacting GitHub
    /// or acquiring locks on a current-schema database.
    pub fn show(&self, project: &ProjectRef, address: &TodoAddress) -> Result<TodoView, WorkError> {
        if let Some(home) = self.elsewhere_at(project, address)? {
            return home.read(RemoteOperation::Show);
        }
        let s = Session::open_read(self, project)?;
        let index = s.locate(address)?;
        Ok(view(&s, index))
    }

    /// The todo `id` whatever became of it.
    pub(super) fn show_by_id(
        &self,
        project: &ProjectRef,
        id: &TodoId,
    ) -> Result<Option<TodoView>, WorkError> {
        let s = Session::open_read(self, project)?;
        Ok(s.find_id(id).map(|index| view(&s, index)))
    }

    /// [`Work::show`] with the todo's ledger, as the computer that records it
    /// has both. A todo of another computer that runs here shows the
    /// checkout here.
    pub fn shown(
        self,
        project: &ProjectRef,
        address: &TodoAddress,
    ) -> Result<ShownTodo, WorkError> {
        if let Some(home) = self.elsewhere_at(project, address)?
            && !home.in_its_checkout()?
        {
            return home.read(RemoteOperation::ShowAll);
        }
        self.shown_here(project, address)
    }

    /// The todo with a ledger that observes this computer's checkouts.
    pub(super) fn shown_here(
        self,
        project: &ProjectRef,
        address: &TodoAddress,
    ) -> Result<ShownTodo, WorkError> {
        let view = self.show(project, address)?;
        let runs_on = super::_placement::runs_on(&self.placements()?, &view.record.id);
        let (home, env) = (self.home().clone(), self.env().clone());
        let ledger = crate::workflow::Workflow::new(home, std::sync::Arc::new(self), env)
            .ledger_for_view(&project.root, &view)
            .map_err(|error| error.to_string());
        Ok(ShownTodo {
            view,
            ledger,
            runs_on,
        })
    }

    /// Every record of the project's work this computer holds, retained
    /// ones included, for evaluation (`eval-report`, "Evidence source"):
    /// read from the local record alone, with no GitHub request.
    pub fn recorded_work(&self, project: &ProjectRef) -> Result<RecordedWork, WorkError> {
        let store = self.local_store_checked(project)?;
        Ok(RecordedWork {
            records: store.items()?.into_iter().map(|it| it.record).collect(),
        })
    }

    /// The records this computer holds for `project`, read from its local
    /// record alone: for a project whose checkout or configuration is not
    /// available, or that no longer tracks work, its recorded history.
    pub fn stored_work(
        &self,
        project: &instrukt_core::ids::ProjectSlug,
    ) -> Result<Vec<TodoRecord>, WorkError> {
        Ok(super::_store::read_items(&self.home, project)?
            .into_iter()
            .map(|item| item.record)
            .collect())
    }

    /// The project's todos as this computer's state database holds them:
    /// no listing ever reads GitHub.
    pub fn list(&self, project: &ProjectRef, selection: Selection) -> Result<Listing, WorkError> {
        if let Some(home) = self.list_elsewhere(project)? {
            return home.list(selection);
        }
        // A local read: no GitHub request, and no lock on a current schema;
        // a database behind this build's schema migrates once under the
        // writer lock (`state-database`, "Writing"). Withdrawn work past its
        // recovery window is left out; a writing command purges it.
        let store = self.local_store_checked(project)?;
        let (items, has_board) = match selection {
            Selection::Active => store.list_snapshot()?,
            Selection::Iceboxed | Selection::Removed | Selection::Delivered => {
                (store.items()?, false)
            }
        };
        let now = self.now();
        let items: Vec<LocalItem> = items
            .into_iter()
            .filter(|it| !past_recovery(&it.record, now))
            .collect();
        let machine = machine::machine_id(&self.home)?;
        let placed = self.placements()?;
        let wanted = match selection {
            Selection::Active => vec![TodoStatus::Active, TodoStatus::StructuralHolder],
            Selection::Iceboxed => vec![TodoStatus::Iceboxed],
            Selection::Removed => vec![TodoStatus::Removed],
            Selection::Delivered => vec![TodoStatus::Delivered],
        };
        let mut entries: Vec<ListEntry> = items
            .iter()
            .filter(|it| wanted.contains(&it.record.status))
            .map(|it| {
                let evidence = super::_ports::to_evidence(it.record.clone(), Vec::new());
                let phase = match crate::workflow::dispatch_phase(&evidence) {
                    instrukt_core::config::AutostartPhase::Work => ListPhase::Work,
                    instrukt_core::config::AutostartPhase::Prep => {
                        if it.record.bindings.is_empty() && it.record.stamps.is_empty() {
                            ListPhase::NotStarted
                        } else {
                            ListPhase::Preparation
                        }
                    }
                };
                ListEntry {
                    record: it.record.clone(),
                    reflection: status_of(it),
                    ready: false,
                    claimed_on: it
                        .record
                        .claim
                        .as_ref()
                        .map(|c| c.machine.clone())
                        .filter(|on| on != &machine),
                    phase,
                    runs_on: super::_placement::runs_on(&placed, &it.record.id),
                }
            })
            .collect();
        let delivered: BTreeSet<TodoId> = items
            .iter()
            .map(|it| &it.record)
            .filter(|r| r.status == TodoStatus::Delivered)
            .map(|r| r.id.clone())
            .collect();
        for entry in &mut entries {
            entry.ready = entry.record.after.iter().all(|r| delivered.contains(&r.id));
        }
        Ok(Listing {
            entries: order(entries),
            has_board,
        })
    }

    pub fn update(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        request: UpdateRequest,
        events: Option<&dyn EventLog>,
    ) -> Result<Outcome<UpdateReport>, WorkError> {
        if let Some(home) = self.elsewhere(project, slug)? {
            return home.update(request);
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(slug)?;
        let actor = s.actor()?;
        let warnings =
            s.commit_with_events("updated", events.map(|log| (log, [].as_slice())), |s| {
                apply_update(s, index, &request, &actor)
            })?;
        Ok(Outcome {
            value: UpdateReport {
                record: s.items[index].record.clone(),
                warnings,
            },
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }

    pub fn freeze(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
    ) -> Result<Outcome<TodoRecord>, WorkError> {
        if let Some(home) = self.elsewhere(project, slug)? {
            return home.change(RemoteOperation::Freeze);
        }
        self.transition(project, slug, "frozen", |record, _| {
            if record.status != TodoStatus::Active {
                return Err(WorkError::refused(format!(
                    "only active work is parked; `{}` is {}",
                    record.slug,
                    status_word(record.status)
                )));
            }
            record.status = TodoStatus::Iceboxed;
            Ok(())
        })
    }

    pub fn unfreeze(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
    ) -> Result<Outcome<TodoRecord>, WorkError> {
        if let Some(home) = self.elsewhere(project, slug)? {
            return home.change(RemoteOperation::Unfreeze);
        }
        self.transition(project, slug, "unfrozen", |record, _| {
            if record.status != TodoStatus::Iceboxed {
                return Err(WorkError::refused(format!(
                    "`{}` is not in the icebox",
                    record.slug
                )));
            }
            record.status = TodoStatus::Active;
            Ok(())
        })
    }

    /// `instrukt todo remove`: withdraws the live todo `slug` and releases
    /// its working resources intent-free (`todos`, "Parking, withdrawal and
    /// delivery").
    ///
    /// 1. Under `state/worktree-release.lock`, preflight all linked worktrees,
    ///    the empty task workspace, and the local work branch; refuse before
    ///    releasing anything if uncommitted work, a lock, workspace files, or
    ///    a primary-checkout conflict is present.
    /// 2. Release linked worktrees via `git::move_aside_and_remove`, remove
    ///    any empty task workspace, and re-read the local work branch tip.
    /// 3. Commit `TodoStatus::Removed` with the exact `ReleasedBranch`
    ///    recovery commit SHA and released worktree paths in one short writer
    ///    transaction (applying optimistic concurrency admission).
    /// 4. Outside `state/writer.lock` (still holding `worktree-release.lock`),
    ///    compare-and-delete the local work branch against that exact SHA.
    pub fn remove(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
    ) -> Result<Outcome<TodoRecord>, WorkError> {
        if let Some(home) = self.elsewhere(project, slug)? {
            return home.change(RemoteOperation::Remove);
        }
        let mut s = Session::open(self, project)?;
        let store = Store::new(&self.home, &project.slug);
        let index = s.enter(slug)?;
        writable(&s.items[index].record)?;
        let base = s.base(index).ok_or_else(|| {
            WorkError::refused(format!("`{slug}` has no stored record to withdraw"))
        })?;
        // The withdrawal acts from the project's primary checkout: it holds
        // the project's workspace and HEAD, and is never one of the linked
        // worktrees the release moves away, which the command may run in.
        let checkout = instrukt_core::repository::primary_worktree(&project.root)
            .map_err(|err| WorkError::refused(err.to_string()))?;
        let releasing = WorktreeReleaseLock::acquire(&self.home)?;
        let prepared = release_worktrees_and_prepare_branch(&checkout, &base.record)?;
        let row = match store.withdraw(
            &base,
            slug,
            s.now,
            prepared.branch.clone(),
            prepared.worktrees,
            self.remote(),
        )? {
            Ok(row) => row,
            Err(refusal) => return Err(s.refusal(index, refusal)),
        };
        s.take_written(index, row, "removed");
        if let Some(ref branch) = prepared.branch {
            delete_released_branch(&checkout, branch);
        }
        let id = &s.items[index].record.id;
        let exchanged = s
            .default_branch()
            .and_then(|base| github::tracked_remote(&checkout, &base))
            .map_err(WorkError::from)
            .and_then(|remote| match remote {
                Some(remote) => super::_handover::forget(&checkout, &remote, id),
                None => Ok(()),
            });
        if let Err(error) = exchanged {
            tracing::warn!(event = "work_withdrawal_exchange_left", todo = %slug, %error);
        }
        drop(releasing);
        Ok(Outcome {
            value: s.items[index].record.clone(),
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }

    /// Restores withdrawn work by identity or an unambiguous slug.
    pub fn reactivate(
        &self,
        project: &ProjectRef,
        key: &str,
    ) -> Result<Outcome<TodoRecord>, WorkError> {
        if let Some(home) = self.list_elsewhere(project)? {
            return home.reactivate(key);
        }
        let mut s = Session::open(self, project)?;
        // An identity, a slug, or `<slug>@<identity-prefix>`.
        let address: Option<TodoAddress> = key.parse().ok();
        let wanted = |record: &TodoRecord| {
            record.status == TodoStatus::Removed
                && (record.id.as_str() == key || address.as_ref().is_some_and(|a| a.names(record)))
        };
        let removed: Vec<usize> = s
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| wanted(&it.record))
            .map(|(i, _)| i)
            .collect();
        // One withdrawn todo is restored; several are refused naming each.
        let index = match removed.as_slice() {
            [index] => *index,
            [] => return Err(no_withdrawn(key)),
            several => {
                let records: Vec<TodoRecord> =
                    several.iter().map(|i| s.items[*i].record.clone()).collect();
                return Err(super::_session::several(
                    &format!("`{key}`"),
                    records.iter(),
                ));
            }
        };
        let slug = s.items[index].record.slug.clone();
        if s.live_ref(&slug).is_some() {
            return Err(WorkError::refused(format!(
                "a live todo is named `{slug}`; restoring would make the name ambiguous — rename one first"
            )));
        }
        let id = s.items[index].record.id.clone();
        s.set_target(&id);
        // A child restored after its group completed (or already qualifies for
        // completion) returns ungrouped without reopening delivered work. The
        // transaction rechecks this against live rows under the writer lock.
        let detach_group = if let Some(parent) = s.items[index].record.group.clone() {
            match s.record_by_id(&parent.id).map(|record| record.status) {
                Some(TodoStatus::Delivered) => true,
                Some(TodoStatus::StructuralHolder) => {
                    let group_nodes: Vec<super::_graph::GroupNode> = s
                        .items
                        .iter()
                        .map(|it| super::_graph::GroupNode::of(&it.record))
                        .collect();
                    super::_graph::completable_holders(&group_nodes, &BTreeSet::new(), None)
                        .contains(&parent.id)
                }
                _ => false,
            }
        } else {
            false
        };
        s.commit_with(
            "reactivated",
            |s| {
                let record = &mut s.items[index].record;
                let from = record
                    .removal
                    .take()
                    .map_or(TodoStatus::Active, |removal| removal.from);
                record.status = from;
                if detach_group {
                    record.group = None;
                }
                s.items[index].reflection.etag = None;
                Ok(())
            },
            |tx| super::_mentions_db::clear_surface_etags_in_tx(tx, &project.slug, id.as_str()),
        )?;
        Ok(Outcome {
            value: s.items[index].record.clone(),
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }

    pub fn deliver(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        commit: &CommitSha,
    ) -> Result<Outcome<TodoRecord>, WorkError> {
        if self.elsewhere(project, slug)?.is_some() {
            return Err(WorkError::refused(format!(
                "`{slug}` is recorded on your home computer, where its delivery is recorded too"
            )));
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(slug)?;
        if s.items[index].record.status != TodoStatus::Active {
            return Err(WorkError::refused(format!(
                "only active work is delivered; `{slug}` is {}",
                status_word(s.items[index].record.status)
            )));
        }
        let object = format!("{commit}^{{commit}}");
        match git::run(&project.root, ["cat-file", "-e", object.as_str()]) {
            Ok(_) => {}
            Err(git::GitError::Failed { .. }) => {
                return Err(WorkError::refused(format!(
                    "{commit} is not a commit of this repository; delivery names the actual delivered commit"
                )));
            }
            Err(err) => return Err(err.into()),
        }
        let actor = s.actor()?;
        let now = s.now;
        let id = s.items[index].record.id.clone();
        let db_path = self.home.state_db_file();
        s.commit_with(
            "delivered",
            |s| {
                let record = &mut s.items[index].record;
                record.delivery = Some(Delivery {
                    commit: commit.clone(),
                    at: now,
                    by: actor,
                });
                record.status = TodoStatus::Delivered;
                Ok(())
            },
            |tx| {
                super::_mentions_db::prune_todo_mentions_in_tx(
                    tx,
                    &db_path,
                    &project.slug,
                    id.as_str(),
                )
            },
        )?;
        Ok(Outcome {
            value: s.items[index].record.clone(),
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }

    /// Record a stamp and any integration event in one transaction; replay retains the original fact.
    pub fn stamp(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        request: &StampRequest,
        cwd: &Path,
        events: Option<&dyn EventLog>,
    ) -> Result<Outcome<StampRecord>, WorkError> {
        self.stamp_with(
            project,
            slug,
            request,
            cwd,
            events,
            &StampOptions::default(),
        )
    }

    /// Record a stamp with optional caller assignment role and session-presence
    /// override (used by post-attempt `build_review --commit <sha>` revisions).
    pub fn stamp_with(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        request: &StampRequest,
        cwd: &Path,
        events: Option<&dyn EventLog>,
        options: &StampOptions<'_>,
    ) -> Result<Outcome<StampRecord>, WorkError> {
        if let Some(home) = self.elsewhere(project, slug)? {
            return home.stamp(request);
        }
        // Check active-turn provenance outside `writer.lock` before admitting
        // local human approvals (`--by human`) or `--carry-from` (`approvals`).
        if matches!(
            request,
            StampRequest::Approval { .. } | StampRequest::CarriedApproval { .. }
        ) {
            self.check_local_approval_turn_guard(project, slug)?;
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(slug)?;
        let record = s.items[index].record.clone();
        let session = s.caller_session()?;
        let completion = _attempts::completion_binding(&record, session.as_ref(), request);
        let closing_holder = record.status == TodoStatus::StructuralHolder
            && matches!(request, StampRequest::RoleComplete);
        if record.status != TodoStatus::Active && !closing_holder {
            return Err(WorkError::refused(format!(
                "stamps record facts of active work; `{slug}` is {}",
                status_word(record.status)
            )));
        }
        let completed_head = completion
            .map(|index| _attempts::completion_head(&record.bindings[index], self.checkouts(), cwd))
            .transpose()?
            .flatten();
        let mut workspace_head = completed_head.as_ref();
        let ready_head;
        if matches!(
            request,
            StampRequest::BuildStarted | StampRequest::FinalizeReady
        ) {
            let irreversible_sign_off = s.config.workflow_irreversible_sign_off()?;
            if matches!(request, StampRequest::FinalizeReady) {
                ready_head = _attempts::readiness(
                    &record,
                    self.checkouts(),
                    cwd,
                    &project.root,
                    irreversible_sign_off,
                )?;
                let owner_approval_required = s.config.review_owner_approval()?;
                if let Some(pull_number) = s.items[index].reflection.pull {
                    let lacks_owner = super::review::_coreview_store::head_lacks_owner_approval(
                        self.home(),
                        &project.slug,
                        pull_number,
                        &ready_head,
                        owner_approval_required,
                    )
                    .map_err(|error| WorkError::refused(error.to_string()))?;
                    if lacks_owner {
                        return Err(WorkError::refused(format!(
                            "pull request #{pull_number} on `{slug}` requires owner approval on head {ready_head} before finalizing"
                        )));
                    }
                } else if owner_approval_required {
                    return Err(WorkError::refused(format!(
                        "`{slug}` requires owner approval on head {ready_head} before finalizing (`review.owner_approval: true`), and no owner-approved pull request head is recorded yet"
                    )));
                }
                workspace_head = Some(&ready_head);
            } else {
                _attempts::require_prd_approval(&record)?;
                if record.hold.is_some() {
                    return Err(WorkError::refused(format!(
                        "`{slug}` is on hold; release the hold before starting build"
                    )));
                }
                let histories = artifact_histories(&record);
                let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
                if crate::workflow::irreversibility_sign_off_owed(&evidence, irreversible_sign_off)
                {
                    if !crate::workflow::waiting_for_irreversibility_sign_off(
                        &evidence,
                        irreversible_sign_off,
                    ) && let Some(prep_digest) = crate::evidence::preparation_digest(&histories)
                    {
                        let actor = s.actor()?;
                        let (model, model_provenance) = s.model_of(&actor);
                        let role = role_of(&record, &actor);
                        let eval_fingerprint =
                            EvalFingerprint::current(self.home())?.map(|f| f.fingerprint);
                        let now = s.now;
                        s.commit_refusal("irreversibility wait", |s| {
                            let rec = &mut s.items[index].record;
                            let sequence = rec.next_sequence();
                            rec.stamps.push(StampRecord {
                                source_comment_key: None,
                                fact: StampFact::IrreversibilityWait {
                                    target: prep_digest,
                                },
                                at: now,
                                actor,
                                model,
                                eval_fingerprint,
                                role,
                                human_involved: None,
                                sequence,
                                model_provenance,
                            });
                            Ok(())
                        })?;
                    }
                    _attempts::require_irreversibility_sign_off(
                        &s.items[index].record,
                        irreversible_sign_off,
                    )?;
                }
                let autostart = s.config.runner_autostart()?;
                if !crate::evidence::in_active_build(&record.stamps, &histories)
                    && !crate::evidence::work_gate_released(&record.stamps, &histories)
                    && should_gate_build_entry(&autostart, &record)
                {
                    let actor = s.actor()?;
                    let (model, model_provenance) = s.model_of(&actor);
                    let meta = WorkGateMeta {
                        role: role_of(&record, &actor),
                        actor,
                        now: s.now,
                        eval_fingerprint: EvalFingerprint::current(self.home())?
                            .map(|f| f.fingerprint),
                        model,
                        model_provenance,
                    };
                    let plan = record
                        .current_digest(artifact_names::IMPLEMENTATION_PLAN)
                        .cloned();
                    s.commit_refusal("work gate held", |s| {
                        place_work_gate_hold(&mut s.items[index].record, plan, &meta);
                        Ok(())
                    })?;
                    return Err(work_gate_refusal(&s.items[index].record));
                }
            }
        }
        let task_start = if let StampRequest::TaskFiringStarted { occurrence } = request {
            let caller = session.as_ref().ok_or_else(|| {
                WorkError::refused(
                    "recording a task firing start requires the preparing agent session",
                )
            })?;
            Some(super::_tasks::validate_task_run_start(
                &s,
                index,
                caller,
                *occurrence,
            )?)
        } else {
            None
        };
        let base = s.default_branch()?;
        // A hotfix deferral's follow-up resolves among the project's open
        // todos, which only the work session sees; resolution judges it.
        let follow_up = match request {
            StampRequest::VerificationDisposition {
                follow_up: Some(slug),
                ..
            } => s.live_ref(slug).map(|todo| todo.reference()),
            _ => None,
        };
        let resolved = _stamps::resolve(
            request,
            &record,
            &StampInputs {
                checkouts: self.checkouts(),
                cwd,
                project_root: &project.root,
                base_branch: &base,
                session: session.as_ref(),
                follow_up: follow_up.as_ref(),
                completion: completion.map(|index| &record.bindings[index]),
                workspace_head,
                task_start: task_start.as_ref(),
            },
        )?;
        let actor = s.actor()?;
        if let StampFact::BuildVerdict {
            verdict,
            target: commit,
            report,
        } = &resolved.fact
        {
            if *verdict == crate::evidence::BuildVerdict::Approve
                && let (Some(index), Some(head)) = (completion, completed_head.as_ref())
                && record.bindings[index].attempt.base_head.as_ref() != Some(head)
            {
                return Err(WorkError::refused(
                    "approval and verification pass require a session that did not change the workspace head",
                ));
            }
            crate::workflow::require_independent(&record, &project.root, commit, &actor)?;
            if let StampRequest::BuildVerdict {
                commit: Some(sha), ..
            } = request
            {
                if record
                    .bindings
                    .iter()
                    .any(|b| b.is_open_role_attempt() && b.role.as_str() == "build-reviewer")
                {
                    return Err(WorkError::refused(
                        "`--commit` is for post-attempt revisions after `build-reviewer` completes; complete the open `build-reviewer` attempt without `--commit`",
                    ));
                }
                let prior = record.stamps.iter().rev().find(|prior| {
                    matches!(
                        &prior.fact,
                        StampFact::BuildVerdict { target, .. } if target == sha
                    )
                });
                let Some(prior) = prior else {
                    return Err(WorkError::refused(format!(
                        "`--commit {sha}` requires an existing `build_review` verdict on {sha}"
                    )));
                };
                let remote_canonical = format!("refs/remotes/origin/{base}");
                let canonical = if git::succeeds(
                    &project.root,
                    [
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        remote_canonical.as_str(),
                    ],
                )? {
                    remote_canonical
                } else {
                    base.clone()
                };
                if git::succeeds(
                    &project.root,
                    [
                        "merge-base",
                        "--is-ancestor",
                        sha.as_str(),
                        canonical.as_str(),
                    ],
                )? {
                    return Err(WorkError::refused(format!(
                        "canonical branch {canonical} already contains {sha}; a `build_review` revision is admitted only before the commit reaches the canonical branch"
                    )));
                }
                if let StampFact::BuildVerdict {
                    verdict: prior_verdict,
                    report: prior_report,
                    ..
                } = &prior.fact
                    && prior_verdict == verdict
                    && prior_report == report
                {
                    return Err(WorkError::refused(format!(
                        "revision of {sha} changes neither verdict nor `review-findings` report; answers and rejected co-review points use `instrukt review reply` without recording a new stamp"
                    )));
                }
                if let Actor::Session(prior_session) = &prior.actor
                    && prior.actor != actor
                {
                    let state = instrukt_runner::state::RunnerState::new(self.home());
                    let fallback_presence = instrukt_runner::review::RuntimePresence::new(
                        self.home(),
                        self.env(),
                        self.runtimes(),
                        &state,
                        Some(self),
                        &project.slug,
                        s.now,
                    );
                    let presence: &dyn instrukt_runner::review::SessionPresence =
                        options.presence.unwrap_or(&fallback_presence);
                    match presence.presence(&prior_session.to_string()) {
                        instrukt_runner::review::PresenceAnswer::NotHeld => {}
                        instrukt_runner::review::PresenceAnswer::Held => {
                            return Err(WorkError::refused(format!(
                                "{sha}'s latest `build_review` verdict was recorded by session {prior_session}, which is still held by the runtime; only that session may revise it"
                            )));
                        }
                        instrukt_runner::review::PresenceAnswer::CannotSay => {
                            return Err(WorkError::refused(format!(
                                "cannot confirm whether prior reviewer session {prior_session} is absent; failing closed on revision order for {sha}"
                            )));
                        }
                    }
                }
            }
        } else if let StampFact::PreparationVerdict {
            phase: crate::evidence::PreparationReview::PrdReview,
            ..
        } = &resolved.fact
        {
            if let (Some(index), Some(head)) = (completion, completed_head.as_ref())
                && record.bindings[index].attempt.base_head.as_ref() != Some(head)
            {
                return Err(WorkError::refused(
                    "an independent `prd_review` verdict requires a session that did not change the workspace head",
                ));
            }
            crate::workflow::require_independent_prd_reviewer(&record, &actor)?;
        } else if let StampFact::VerificationDisposition {
            disposition: VerificationDisposition::Pass,
            commit,
            ..
        } = &resolved.fact
        {
            if let (Some(index), Some(head)) = (completion, completed_head.as_ref())
                && record.bindings[index].attempt.base_head.as_ref() != Some(head)
            {
                return Err(WorkError::refused(
                    "approval and verification pass require a session that did not change the workspace head",
                ));
            }
            crate::workflow::require_independent(&record, &project.root, commit, &actor)?;
        }
        let (model, model_provenance) = s.model_of(&actor);
        let mut fact = resolved.fact;
        if let StampFact::DriftReviewed {
            artifact,
            grounding,
            ..
        } = &mut fact
        {
            // The judgment holds only while what it assessed is unchanged:
            // record the grounding current now.
            let latest_version = record
                .artifact(artifact.as_str())
                .and_then(|a| a.versions.last());
            let content = latest_version
                .and_then(|v| v.content.clone())
                .unwrap_or_default();
            let prior_owned = prior_owned_for_version(&record, artifact);
            *grounding = grounding_now(&mut s, index, artifact.as_str(), &content, &prior_owned)?;
        }
        let stamp = StampRecord {
            source_comment_key: None,
            fact,
            at: s.now,
            role: task_start
                .as_ref()
                .and_then(|v| v.role.clone())
                .or_else(|| completion.map(|index| record.bindings[index].role.clone()))
                .or_else(|| role_of(&record, &actor))
                .or_else(|| options.caller_role.cloned()),
            actor: actor.clone(),
            model,
            eval_fingerprint: EvalFingerprint::current(self.home())?.map(|f| f.fingerprint),
            human_involved: None,
            sequence: 0,
            model_provenance,
        };
        // The finalize-ready handoff commits with its `workflow.finalized`
        // event, in one transaction.
        let handoff = match &stamp.fact {
            StampFact::FinalizeReady { commit } => {
                let log = events.ok_or_else(|| {
                    WorkError::refused(
                        "the finalize-ready handoff appends `workflow.finalized` to the runner's event log, which this build does not provide",
                    )
                })?;
                tracing::info!(
                    event = "work_finalize_handoff",
                    project = %project.slug,
                    todo = %slug,
                    commit = %commit,
                    "workflow.finalized handed to the event log"
                );
                Some((
                    log,
                    vec![Event::WorkflowFinalized {
                        project: project.slug.clone(),
                        todo: slug.clone(),
                        revision: commit.clone(),
                    }],
                ))
            }
            _ => None,
        };
        if resolved.already_recorded {
            // The runner stamped this run's start; nothing new to record.
            if let Some((log, events)) = &handoff {
                for event in events {
                    s.log_event(*log, event)?;
                }
            }
            let retained = record
                .stamps
                .iter()
                .rev()
                .find(|prior| prior.fact == stamp.fact)
                .cloned()
                .ok_or_else(|| WorkError::refused("replayed fact has no retained stamp"))?;
            return Ok(Outcome {
                value: retained,
                reflection: s.status(index),
                docs_changed: std::mem::take(&mut s.docs_changed),
            });
        }
        if completion.is_none() {
            let replay = if _attempts::completes_attempt(request) {
                completion_replay(&record, self.checkouts(), cwd, &stamp)?
            } else {
                None
            };
            let replay = replay
                .or_else(|| record_only_replay(&record, &stamp.fact, &stamp.actor))
                .or_else(|| current_drift_replay(&record, &stamp.fact, &stamp.actor));
            if let Some(prior) = replay {
                return Ok(Outcome {
                    value: prior.clone(),
                    reflection: s.status(index),
                    docs_changed: std::mem::take(&mut s.docs_changed),
                });
            }
        }
        if closing_holder && completion.is_none() {
            return Err(WorkError::refused(
                "completion on a structural holder requires a bound attempt or its matching replay",
            ));
        }
        let now = s.now;
        let autostart = s.config.runner_autostart()?;
        let irreversible_sign_off = s.config.workflow_irreversible_sign_off()?;
        let events = handoff
            .as_ref()
            .map(|(log, events)| (*log, events.as_slice()));
        let decision = (matches!(
            stamp.fact,
            StampFact::Approval { .. } | StampFact::ChangesRequested { .. }
        ) && stamp.source_comment_key.is_none()
            && !matches!(stamp.actor, Actor::GitHub { .. }))
        .then(|| serde_json::to_string(&stamp))
        .transpose()
        .map_err(|e| WorkError::refused(e.to_string()))?;
        let todo_id = record.id.to_string();
        let db_path = self.home.state_db_file();
        let machine = s.machine()?;
        let delivers_task = resolved.delivers_task;
        let decision_sequence = record.sequence + 1;
        let mut recorded_stamp = None;
        s.commit_with("stamped", |s| {
            let record = &mut s.items[index].record;
            let was_in_active_build =
                crate::evidence::in_active_build(&record.stamps, &artifact_histories(record));
            if let StampFact::DiagnosisUnresolved { reason, .. } = &stamp.fact {
                if let Some(previous) = record.hold.take() {
                    record.hold_history.push(ReleasedHold {
                        hold: previous,
                        released: now,
                        by: actor.clone(),
                    });
                }
                record.hold = Some(HoldRecord {
                    source: HoldSource::Automatic,
                    reason: format!("diagnosis unresolved: {reason}"),
                    needs_human: false,
                    needs_human_by: actor.clone(),
                    needs_human_at: now,
                    by: actor.clone(),
                    at: now,
                });
            }
            if resolved.branch.is_some() {
                record.branch = resolved.branch;
            }
            if matches!(stamp.fact, StampFact::TaskFiringStarted { .. })
                && let Some(caller) = session.as_ref()
            {
                super::_tasks::assign_task_start_claim(record, &machine, caller, now);
            }
            // Ruling H: a claim covers one occurrence's run; that run's
            // outcome (success or error) releases it, so the task returns
            // to pickup. Only the execution holding the claim releases it.
            if resolved.releases_claim {
                record.claim = None;
            }
            let mut stamp = stamp;
            stamp.sequence = record.next_sequence();
            if let StampFact::TaskOutcome { occurrence, .. } = &stamp.fact {
                for binding in &mut record.bindings {
                    if binding.attempt.assignment == AssignmentKind::Task
                        && binding.attempt.occurrence == Some(*occurrence)
                        && binding.attempt.released_at.is_none()
                    {
                        binding.attempt.completion_sequence = Some(stamp.sequence);
                        binding.attempt.released_at = Some(now);
                    }
                }
                if delivers_task {
                    record.status = TodoStatus::Delivered;
                }
            }
            if let Some(binding) = completion {
                let attempt = &mut record.bindings[binding].attempt;
                attempt.completion_sequence = Some(stamp.sequence);
                attempt.completed_head = completed_head;
                attempt.released_at = Some(now);
            }
            let may_place_work_gate = matches!(
                &stamp.fact,
                StampFact::Approval {
                    gate: crate::evidence::ApprovalGate::Irreversibility,
                    ..
                } | StampFact::Irreversibility {
                    irreversible: false,
                    ..
                }
            );
            let gate_meta = WorkGateMeta {
                actor: actor.clone(),
                now,
                role: stamp.role.clone(),
                eval_fingerprint: stamp.eval_fingerprint.clone(),
                model: stamp.model.clone(),
                model_provenance: stamp.model_provenance,
            };
            recorded_stamp = Some(stamp.clone());
            record.stamps.push(stamp);
            if may_place_work_gate {
                place_work_gate_hold_after_sign_off(
                    record,
                    &autostart,
                    irreversible_sign_off,
                    was_in_active_build,
                    &gate_meta,
                );
            }
            Ok(())
        },|tx|{
            if let Some((log,events))=events {for event in events {log.append(tx,event)?;}}
            if let Some(content)=decision {
                tx.execute("INSERT INTO approval_attention(todo_id,decision_sequence,content,state) VALUES (?1,?2,?3,'pending') ON CONFLICT DO NOTHING",instrukt_core::state_db::rusqlite::params![todo_id,decision_sequence,content]).map_err(instrukt_core::state_db::StateDbError::sqlite(std::path::Path::new(tx.path().unwrap_or(""))))?;
            }
            if delivers_task {
                super::_mentions_db::prune_todo_mentions_in_tx(
                    tx,
                    &db_path,
                    &project.slug,
                    todo_id.as_str(),
                )?;
            }
            Ok(())
        })?;
        Ok(Outcome {
            value: recorded_stamp
                .ok_or_else(|| WorkError::refused("the stamp was not recorded"))?,
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }

    /// `instrukt todo artifacts write`: appends a version, unless the write
    /// changes nothing about the current one.
    pub fn write_artifact(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        name: &str,
        content: &str,
    ) -> Result<Outcome<Version>, WorkError> {
        if !valid_artifact_name(name) {
            return Err(WorkError::refused(format!(
                "`{name}` is not an artifact name: lowercase letters, digits, `_` and `-`, starting with a letter"
            )));
        }
        if content.trim().is_empty() {
            return Err(WorkError::refused("an artifact version needs content"));
        }
        if let Some(home) = self.elsewhere(project, slug)? {
            return home.write_artifact(name, content);
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(slug)?;
        let record = &s.items[index].record;
        writable(record)?;
        if record.status == TodoStatus::StructuralHolder {
            return Err(WorkError::refused(format!(
                "`{slug}` is a structural holder; its artifacts are frozen evidence of the split"
            )));
        }
        // Provenance: the upstream artifacts as they stand now.
        let derived_from = upstream_of(name)
            .iter()
            .map(|upstream| Upstream {
                artifact: ArtifactName::new(*upstream),
                digest: record.current_digest(upstream).cloned(),
            })
            .collect();
        let grounding = grounding_now(&mut s, index, name, content, &[])?;
        let version = Version {
            digest: digest_of(content),
            writer: s.actor()?,
            created: s.now,
            derived_from,
            sequence: 0,
            grounding,
            remote: None,
            content: Some(content.to_owned()),
        };
        // A write matching the current version's content, provenance and writer records nothing.
        if let Some(current) = s.items[index].record.current_version(name)
            && current.repeats(&version)
        {
            let value = current.clone();
            let docs_changed = std::mem::take(&mut s.docs_changed);
            let reflection = s.status(index);
            return Ok(Outcome {
                value,
                reflection,
                docs_changed,
            });
        }
        s.commit("artifact written", |s| {
            let record = &mut s.items[index].record;
            let mut version = version;
            version.sequence = record.next_sequence();
            match record
                .artifacts
                .iter_mut()
                .find(|a| a.name.as_str() == name)
            {
                Some(artifact) => artifact.versions.push(version),
                None => record.artifacts.push(Artifact {
                    name: ArtifactName::new(name),
                    address: None,
                    versions: vec![version],
                }),
            }
            Ok(())
        })?;
        let written = s.items[index]
            .record
            .artifact(name)
            .and_then(|a| a.versions.last())
            .cloned()
            .ok_or_else(|| WorkError::refused("the artifact version was not recorded"))?;
        Ok(Outcome {
            value: written,
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }

    /// The project's local store, for a read of the local record alone: its
    /// configuration loaded and its code checked to be on GitHub, with no
    /// lock taken and no GitHub request.
    fn local_store_checked(&self, project: &ProjectRef) -> Result<Store, WorkError> {
        let config = Configuration::load(&self.home, Some(&project.root))?;
        let api_url = github::api_url(&self.home)?;
        if let github::CodeHost::Elsewhere { reason } =
            github::code_host(&config, &api_url, &project.root)?
        {
            return Err(WorkError::CodeNotOnGitHub { reason });
        }
        Ok(Store::new(&self.home, &project.slug))
    }

    /// The record `address` names as this computer holds it (`github-record`,
    /// "Artifacts and stamps"), with no GitHub request and, on a current
    /// schema, no lock (an older one migrates once under the writer lock).
    /// A plain slug is the live local item; `<slug>@<identity-prefix>` an
    /// exact local entry, retained ones included. A todo this computer's
    /// record does not hold is unknown.
    fn local_record(
        &self,
        project: &ProjectRef,
        address: &TodoAddress,
    ) -> Result<TodoRecord, WorkError> {
        let store = self.local_store_checked(project)?;
        let items = store.items()?;
        let now = self.now();
        let items: Vec<LocalItem> = items
            .into_iter()
            .filter(|it| !past_recovery(&it.record, now))
            .collect();
        let found = match address.identity {
            None => find_in(&items, &address.slug, false),
            Some(_) => exact_local(&items, address)?,
        };
        match found {
            Some(index) => Ok(items[index].record.clone()),
            None => Err(WorkError::UnknownTodo {
                project: project.slug.clone(),
                todo: address.slug.clone(),
            }),
        }
    }

    /// A todo's artifacts and their retained versions, from the record this
    /// computer holds ([`Work::local_record`]).
    pub fn list_artifacts(
        &self,
        project: &ProjectRef,
        address: &TodoAddress,
    ) -> Result<Vec<Artifact>, WorkError> {
        if let Some(home) = self.elsewhere_at(project, address)? {
            let view: TodoView = home.read(RemoteOperation::Show)?;
            return Ok(view.record.artifacts);
        }
        Ok(self.local_record(project, address)?.artifacts)
    }

    /// The content of the current version of artifact `name`.
    pub fn read_artifact(
        &self,
        project: &ProjectRef,
        address: &TodoAddress,
        name: &str,
    ) -> Result<String, WorkError> {
        if let Some(home) = self.elsewhere_at(project, address)? {
            return home.read(RemoteOperation::ReadArtifact { name: name.into() });
        }
        let record = self.local_record(project, address)?;
        let version = record
            .artifact(name)
            .and_then(|a| a.versions.last())
            .ok_or_else(|| no_artifact(&address.slug, name))?;
        version
            .content
            .clone()
            .ok_or_else(|| content_missing(name, version.digest.as_str()))
    }

    /// The line diff between two retained versions of artifact `name`.
    pub fn diff_artifact(
        &self,
        project: &ProjectRef,
        address: &TodoAddress,
        name: &str,
        old: &str,
        new: &str,
    ) -> Result<Vec<DiffLine>, WorkError> {
        if let Some(home) = self.elsewhere_at(project, address)? {
            return home.read(RemoteOperation::DiffArtifact {
                name: name.into(),
                old: old.into(),
                new: new.into(),
            });
        }
        let record = self.local_record(project, address)?;
        let slug = &address.slug;
        let artifact = record
            .artifact(name)
            .ok_or_else(|| no_artifact(slug, name))?;
        let content = |digest: &str| -> Result<String, WorkError> {
            let version = version_of(artifact, digest).ok_or_else(|| {
                WorkError::refused(format!(
                    "`{name}` of `{slug}` retains no version {digest}; `instrukt todo artifacts list {slug}` shows its versions"
                ))
            })?;
            version
                .content
                .clone()
                .ok_or_else(|| content_missing(name, digest))
        };
        Ok(diff_lines(&content(old)?, &content(new)?))
    }

    fn transition(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        what: &'static str,
        change: impl FnOnce(&mut TodoRecord, jiff::Timestamp) -> Result<(), WorkError>,
    ) -> Result<Outcome<TodoRecord>, WorkError> {
        let mut s = Session::open(self, project)?;
        let index = s.enter(slug)?;
        let now = s.now;
        s.commit(what, |s| change(&mut s.items[index].record, now))?;
        Ok(Outcome {
            value: s.items[index].record.clone(),
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }
}

/// The manual dispatch hold `actor` places at `at`, as both
/// `instrukt todo create --hold` and `instrukt todo update --hold` record it;
/// a reason that is blank once trimmed is refused.
fn manual_hold(
    hold: &ManualHold,
    actor: &Actor,
    at: jiff::Timestamp,
) -> Result<HoldRecord, WorkError> {
    let reason = hold.reason.trim();
    if reason.is_empty() {
        return Err(WorkError::refused(
            "a hold records why the work must wait; the reason is blank",
        ));
    }
    Ok(HoldRecord {
        source: HoldSource::Manual,
        reason: reason.to_owned(),
        needs_human: hold.needs_human,
        needs_human_by: actor.clone(),
        needs_human_at: at,
        by: actor.clone(),
        at,
    })
}

/// The record change `instrukt todo update` asks for; returns its
/// warnings.
fn apply_update(
    s: &mut Session<'_>,
    index: usize,
    request: &UpdateRequest,
    actor: &Actor,
) -> Result<Vec<String>, WorkError> {
    let mut warnings = Vec::new();
    let now = s.now;
    writable(&s.items[index].record)?;
    if let Some(new_slug) = &request.slug {
        if s.items[index].record.implementation_started() {
            return Err(WorkError::refused(
                "implementation has started; the todo keeps its name",
            ));
        }
        let id = s.items[index].record.id.clone();
        ensure_slug_free(s, new_slug, Some(&id))?;
        let record = &mut s.items[index].record;
        if &record.slug != new_slug && !record.prior_slugs.contains(&record.slug) {
            record.prior_slugs.push(record.slug.clone());
        }
        record.slug = new_slug.clone();
        for item in &mut s.items {
            for reference in item
                .record
                .after
                .iter_mut()
                .chain(item.record.group.iter_mut())
            {
                if reference.id == id {
                    reference.slug = new_slug.clone();
                }
            }
        }
    }
    if let Some(kind) = request.kind {
        change_kind(&mut s.items[index].record, kind, request.force)?;
    }
    let record = &mut s.items[index].record;
    if let Some(schedule) = &request.schedule {
        task_field(record, "a schedule")?;
        record.schedule = schedule.clone();
    }
    if let Some(group) = &request.group {
        match group {
            Some(parent) => {
                let target = s
                    .live_ref(parent)
                    .map(|r| r.reference())
                    .ok_or_else(|| unknown(s, parent))?;
                join_group(s, index, &target, actor)?;
            }
            None => s.items[index].record.group = None,
        }
    }
    if let Some(after) = &request.after {
        if after.contains(&s.items[index].record.slug) {
            return Err(WorkError::refused("a todo cannot depend on itself"));
        }
        let refs = resolve_refs(s, after)?;
        s.items[index].record.after = refs;
    }
    if request.after.is_some() || request.group.is_some() {
        warnings.extend(check_prerequisites(s, index)?);
    }
    let (release_model, release_provenance) = s.model_of(actor);
    let release_fingerprint = if request.release {
        EvalFingerprint::current(s.home())?.map(|f| f.fingerprint)
    } else {
        None
    };
    let record = &mut s.items[index].record;
    if request.hold.is_some() && request.hold_needs_human.is_some() {
        return Err(WorkError::refused(
            "pass `--needs-human` either with `--hold` to place a hold or by itself to update an existing hold",
        ));
    }
    if request.release && request.hold_needs_human.is_some() {
        return Err(WorkError::refused(
            "`--needs-human` cannot be combined with `--release`",
        ));
    }
    if request.release {
        let hold = record
            .hold
            .take()
            .ok_or_else(|| WorkError::refused(format!("`{}` is not on hold", record.slug)))?;
        record.hold_history.push(ReleasedHold {
            hold,
            released: now,
            by: actor.clone(),
        });
        let meta = WorkGateMeta {
            actor: actor.clone(),
            now,
            role: role_of(record, actor),
            eval_fingerprint: release_fingerprint,
            model: release_model,
            model_provenance: release_provenance,
        };
        record_work_gate_release_if_held(record, &meta);
    }
    if let Some(manual) = &request.hold {
        let hold = manual_hold(manual, actor, now)?;
        if record.status == TodoStatus::StructuralHolder {
            return Err(WorkError::refused(format!(
                "`{}` is a structural holder; each child carries its own hold",
                record.slug
            )));
        }
        if record.hold.is_some() {
            return Err(WorkError::refused(format!(
                "`{}` is already on hold; a hold's reason is a record and is never restated — release it only when its condition is met or the work is meant to move",
                record.slug
            )));
        }
        record.hold = Some(hold);
    }
    if let Some(needs_human) = request.hold_needs_human {
        let hold = record
            .hold
            .as_mut()
            .ok_or_else(|| WorkError::refused(format!("`{}` is not on hold", record.slug)))?;
        if hold.needs_human != needs_human {
            hold.needs_human = needs_human;
            hold.needs_human_by = actor.clone();
            hold.needs_human_at = now;
        }
    }
    if request.unclaim {
        let caller = s.caller_session()?;
        let machine = s.machine()?;
        let record = &mut s.items[index].record;
        let claim = record.claim.as_ref().ok_or_else(|| {
            WorkError::refused(format!("`{}` holds no execution claim", record.slug))
        })?;
        let holder = claim.machine == machine
            && caller.as_ref().is_some_and(|caller| match &claim.session {
                Some(holder) => holder == caller,
                None => record
                    .bindings
                    .iter()
                    .rev()
                    .find(|binding| {
                        binding.attempt.assignment == AssignmentKind::Task
                            && binding.attempt.released_at.is_none()
                    })
                    .is_some_and(|binding| binding.session.as_ref() == Some(caller)),
            });
        if !holder {
            return Err(WorkError::refused(format!(
                "`{}` is claimed elsewhere; only the claim holder or the bound execution of an unassigned task claim releases it",
                record.slug
            )));
        }
        for binding in &mut record.bindings {
            if binding.attempt.assignment == instrukt_runner::interfaces::AssignmentKind::Driver
                && binding.session.as_ref() == caller.as_ref()
                && binding.attempt.released_at.is_none()
            {
                binding.attempt.released_at = Some(now);
            }
        }
        record.claim = None;
    }
    Ok(warnings)
}

fn change_kind(record: &mut TodoRecord, kind: TodoKind, force: bool) -> Result<(), WorkError> {
    if record.kind == kind {
        return Ok(());
    }
    if record.implementation_started() {
        return Err(WorkError::refused(
            "implementation has started; the todo keeps its kind",
        ));
    }
    let leaving_task = record.kind == TodoKind::Task;
    let entering_task = kind == TodoKind::Task;
    let orphans: Vec<String> = record
        .artifacts
        .iter()
        .map(|a| a.name.as_str())
        .filter(|name| {
            (leaving_task && *name == artifact_names::TASK_PLAN)
                || (entering_task && REPOSITORY_ARTIFACTS.contains(name))
        })
        .map(str::to_owned)
        .chain((leaving_task && record.schedule.is_some()).then(|| "the task schedule".to_owned()))
        .collect();
    if !orphans.is_empty() && !force {
        return Err(WorkError::refused(format!(
            "a {} keeps no {}; pass `--force` to change the kind and leave them as orphaned history",
            kind,
            orphans.join(", ")
        )));
    }
    if leaving_task {
        record.schedule = None;
    }
    record.kind = kind;
    Ok(())
}

/// Evidence only repository work produces.
const REPOSITORY_ARTIFACTS: [&str; 6] = [
    artifact_names::PRD,
    artifact_names::ARCHITECTURE,
    artifact_names::DIAGNOSIS,
    artifact_names::IMPLEMENTATION_PLAN,
    artifact_names::QUALITY_CHECKLIST,
    artifact_names::DEFERRALS,
];

fn task_field(record: &TodoRecord, what: &str) -> Result<(), WorkError> {
    if record.kind == TodoKind::Task {
        Ok(())
    } else {
        Err(WorkError::refused(format!(
            "{what} belongs to a task; `{}` is a {}",
            record.slug, record.kind
        )))
    }
}

/// Groups item `index` under `parent`, converting the parent into a
/// structural holder on its first child.
fn join_group(
    s: &mut Session<'_>,
    index: usize,
    parent: &TodoRef,
    actor: &Actor,
) -> Result<(), WorkError> {
    let child = s.items[index].record.reference();
    if parent.id == child.id {
        return Err(WorkError::refused("a todo cannot be its own group"));
    }
    if ancestors(s, &parent.id).contains(&child.id) {
        return Err(WorkError::refused(format!(
            "`{}` is grouped under `{}`; grouping them the other way round makes a loop",
            parent.slug, child.slug
        )));
    }
    let p = s.enter_ref(parent)?;
    let now = s.now;
    let holder = &mut s.items[p].record;
    let convertible = matches!(holder.status, TodoStatus::Active | TodoStatus::Iceboxed);
    if convertible && holder.implementation_started() {
        return Err(WorkError::refused(format!(
            "`{}` cannot become a group: implementation has already started",
            parent.slug
        )));
    }
    let holder_status = s.items[p].record.status;
    match holder_status {
        TodoStatus::StructuralHolder => {
            // Refuse attaching to a still-open holder that already qualifies
            // for completion so a filing cannot defeat catch-up before the
            // next runner pass.
            let group_nodes: Vec<super::_graph::GroupNode> = s
                .items
                .iter()
                .map(|it| super::_graph::GroupNode::of(&it.record))
                .collect();
            if super::_graph::completable_holders(&group_nodes, &BTreeSet::new(), None)
                .contains(&parent.id)
            {
                return Err(WorkError::refused(format!(
                    "`{}` has already completed through its delivered children; a completed group admits no new members",
                    s.items[p].record.slug
                )));
            }
        }
        TodoStatus::Active | TodoStatus::Iceboxed => {
            // Its pending documentation moves to its first child once the
            // whole change is checked and saved (see `Session::commit`).
            s.pending_transfer = Some((s.items[p].record.slug.clone(), child.slug.clone()));
            let holder = &mut s.items[p].record;
            holder.status = TodoStatus::StructuralHolder;
            holder.claim = None;
            if let Some(hold) = holder.hold.take() {
                holder.hold_history.push(ReleasedHold {
                    hold,
                    released: now,
                    by: actor.clone(),
                });
            }
        }
        _ => {
            return Err(WorkError::refused(format!(
                "`{}` cannot become a group: only work still before prepared, or an existing holder, holds children",
                s.items[p].record.slug
            )));
        }
    }
    let reference = s.items[p].record.reference();
    s.items[index].record.group = Some(reference);
    Ok(())
}

/// Moves a new structural holder's pending documentation to its first
/// child (`dependencies-and-holds`, "Structural holders"), the last step of
/// a validated change: the files are rewritten in the working tree and
/// listed for the caller to commit. A docs refusal refuses the conversion.
pub(super) fn transfer_documentation(
    project: &ProjectRef,
    parent: &TodoSlug,
    child: &TodoSlug,
) -> Result<Vec<std::path::PathBuf>, WorkError> {
    match instrukt_core::docs::transfer_pending(&project.root, parent, child) {
        Ok(outcome) => {
            let mut changed = outcome.written;
            changed.extend(
                outcome
                    .renamed
                    .into_iter()
                    .flat_map(|(from, to)| [from, to]),
            );
            Ok(changed)
        }
        Err(instrukt_core::docs::DocsError::TransferRefused { path, reason }) => {
            Err(WorkError::refused(format!(
                "`{parent}` cannot become a group: its pending documentation cannot move to `{child}` ({}: {reason})",
                path.display()
            )))
        }
        Err(err) => Err(err.into()),
    }
}

/// Pure selection of previously-owned snippet IDs applicable to `artifact`'s
/// current version: the current version's recorded owned IDs plus any owned IDs
/// carried by a drift judgment recorded *after* that version (ignoring older
/// judgments that predate an artifact rewrite).
fn prior_owned_for_version(
    record: &TodoRecord,
    artifact: &ArtifactName,
) -> Vec<instrukt_core::ids::SnippetId> {
    let mut prior_owned = Vec::new();
    let latest_version = record
        .artifact(artifact.as_str())
        .and_then(|a| a.versions.last());
    let version_seq = latest_version.map_or(0, |v| v.sequence);
    if let Some(version) = latest_version {
        for snippet in &version.grounding.owned_snippets {
            if !prior_owned.contains(&snippet.id) {
                prior_owned.push(snippet.id.clone());
            }
        }
    }
    if let Some(prior_grounding) = record.stamps.iter().rev().find_map(|s| match &s.fact {
        StampFact::DriftReviewed {
            artifact: prior_artifact,
            grounding,
            ..
        } if prior_artifact == artifact && s.sequence > version_seq => Some(grounding),
        _ => None,
    }) {
        for snippet in &prior_grounding.owned_snippets {
            if !prior_owned.contains(&snippet.id) {
                prior_owned.push(snippet.id.clone());
            }
        }
    }
    prior_owned
}

/// Pure replay check for `StampFact::DriftReviewed`: only the latest drift
/// judgment for the artifact, matching fact and actor, with neither the
/// artifact itself nor any upstream artifact rewritten after that stamp,
/// counts as an idempotent replay.
fn current_drift_replay<'a>(
    record: &'a TodoRecord,
    fact: &StampFact,
    actor: &Actor,
) -> Option<&'a StampRecord> {
    let StampFact::DriftReviewed { artifact, .. } = fact else {
        return None;
    };
    let latest = record.stamps.iter().rev().find(|prior| {
        matches!(
            &prior.fact,
            StampFact::DriftReviewed { artifact: prior_artifact, .. }
                if prior_artifact == artifact
        )
    })?;
    if &latest.fact != fact || &latest.actor != actor {
        return None;
    }
    let rewritten_after = |name: &str| {
        record
            .artifact(name)
            .and_then(|a| a.versions.last())
            .is_some_and(|v| v.sequence > latest.sequence)
    };
    if rewritten_after(artifact.as_str())
        || upstream_of(artifact.as_str())
            .iter()
            .any(|u| rewritten_after(u))
    {
        return None;
    }
    Some(latest)
}

/// The grounding of artifact `name` of item `index` with `content`, as it
/// stands now (`artifact-currency`, "Drift evidence"): canonical head,
/// declared paths and snippets, owned snippets (retaining deleted `prior_owned`
/// IDs as absent), and each prerequisite's artifacts of the kinds `name` derives
/// from.
fn grounding_now(
    s: &mut Session<'_>,
    index: usize,
    name: &str,
    content: &str,
    prior_owned: &[instrukt_core::ids::SnippetId],
) -> Result<crate::evidence::Grounding, WorkError> {
    let (slug, after, bindings) = {
        let record = &s.items[index].record;
        (
            record.slug.clone(),
            record.after.clone(),
            record.bindings.clone(),
        )
    };
    let project_root = instrukt_core::repository::primary_worktree(&s.project.root)
        .map_err(|err| WorkError::refused(err.to_string()))?;
    let candidates = super::_grounding::candidate_worktrees(
        bindings
            .iter()
            .map(|b| (b.attempt.lane, b.worktree.as_deref())),
    );
    let owned_root = super::_grounding::owned_snippet_root(&project_root, &candidates, None)?;
    let mut grounding = super::_grounding::ground(
        s.home(),
        &project_root,
        &owned_root,
        &s.project.slug,
        &s.default_branch()?,
        &slug,
        content,
        prior_owned,
    )?;
    for prerequisite in &after {
        let found = s.record_by_id(&prerequisite.id);
        for upstream in upstream_of(name) {
            grounding.dependencies.push(DependencyDigest {
                id: Some(prerequisite.id.clone()),
                todo: prerequisite.slug.clone(),
                artifact: ArtifactName::new(*upstream),
                digest: found
                    .as_ref()
                    .and_then(|r| r.current_digest(upstream).cloned()),
            });
        }
    }
    Ok(grounding)
}

/// The structural holders above `id`, nearest first.
fn ancestors(s: &Session<'_>, id: &TodoId) -> Vec<TodoId> {
    let mut found = Vec::new();
    let mut current = s.record_by_id(id).and_then(|r| r.group);
    while let Some(parent) = current {
        if found.contains(&parent.id) {
            break;
        }
        found.push(parent.id.clone());
        current = s.record_by_id(&parent.id).and_then(|r| r.group);
    }
    found
}

/// Checks item `index`'s prerequisites against the project graph: no
/// holder above it, no cycle. Returns a warning per iceboxed prerequisite.
fn check_prerequisites(s: &mut Session<'_>, index: usize) -> Result<Vec<String>, WorkError> {
    let record = s.items[index].record.clone();
    if let Some(cycle) = cycle_through(s, &record) {
        let names: Vec<String> = cycle.iter().map(ToString::to_string).collect();
        return Err(WorkError::refused(format!(
            "this change makes `{}` wait on itself: {}",
            record.slug,
            names.join(" → ")
        )));
    }
    let mut warnings = Vec::new();
    for prerequisite in &record.after {
        if s.record_by_id(&prerequisite.id)
            .is_some_and(|r| r.status == TodoStatus::Iceboxed)
        {
            warnings.push(format!(
                "prerequisite `{}` is parked in the icebox; `{}` stays blocked until it is delivered or the edge is removed",
                prerequisite.slug, record.slug
            ));
        }
    }
    Ok(warnings)
}

/// A cycle of waiting through `record`, if the project graph as this
/// computer's record holds it has one: the slugs from `record` back to
/// itself ([`super::_graph::first_cycle`]). The transaction that commits
/// the change judges the graph it holds again.
fn cycle_through(s: &Session<'_>, record: &TodoRecord) -> Option<Vec<TodoSlug>> {
    super::_graph::first_cycle(&wait_graph(s), std::slice::from_ref(&record.id))
}

/// The waiting graph as the session holds it: every local item.
fn wait_graph(s: &Session<'_>) -> Vec<super::_graph::WaitNode> {
    s.items
        .iter()
        .map(|it| super::_graph::WaitNode::of(&it.record, true))
        .collect()
}

fn resolve_refs(s: &mut Session<'_>, slugs: &[TodoSlug]) -> Result<Vec<TodoRef>, WorkError> {
    let mut refs: Vec<TodoRef> = Vec::new();
    for slug in slugs {
        let record = s.live_ref(slug).ok_or_else(|| unknown(s, slug))?;
        if !refs.iter().any(|r| r.id == record.id) {
            refs.push(record.reference());
        }
    }
    Ok(refs)
}

/// The version of `artifact` with `digest`. Writing appends a version even
/// when its content repeats an earlier one, so a digest can name several;
/// the first of them holding its content answers, else the first.
fn version_of<'a>(artifact: &'a Artifact, digest: &str) -> Option<&'a super::_model::Version> {
    let mut matching = artifact
        .versions
        .iter()
        .filter(|v| v.digest.as_str() == digest);
    let first = matching.next()?;
    Some(
        std::iter::once(first)
            .chain(matching)
            .find(|v| v.content.is_some())
            .unwrap_or(first),
    )
}

/// The refusal for an artifact version whose content this computer does
/// not hold.
fn content_missing(name: &str, digest: &str) -> WorkError {
    WorkError::refused(format!(
        "this computer does not hold the content of `{name}` version {digest}"
    ))
}

fn ensure_slug_free(
    s: &mut Session<'_>,
    slug: &TodoSlug,
    except: Option<&TodoId>,
) -> Result<(), WorkError> {
    match s.live_ref(slug) {
        Some(record) if Some(&record.id) != except => Err(WorkError::refused(format!(
            "a live todo is already named `{slug}`"
        ))),
        _ => Ok(()),
    }
}

fn writable(record: &TodoRecord) -> Result<(), WorkError> {
    match record.status {
        TodoStatus::Delivered => Err(WorkError::refused(format!(
            "`{}` is delivered; delivered work is read-only",
            record.slug
        ))),
        TodoStatus::Removed => Err(WorkError::refused(format!(
            "`{}` is withdrawn; restore it with `instrukt todo reactivate {}` first",
            record.slug, record.slug
        ))),
        _ => Ok(()),
    }
}

/// An unchanged completion can replay the retained stamp of the caller's attempt.
fn completion_replay<'r>(
    record: &'r TodoRecord,
    checkouts: super::Checkouts<'_>,
    cwd: &Path,
    proposed: &StampRecord,
) -> Result<Option<&'r StampRecord>, WorkError> {
    let Actor::Session(session) = &proposed.actor else {
        return Ok(None);
    };
    let Some(binding) = record.bindings.iter().rev().find(|binding| {
        binding.session.as_ref() == Some(session)
            && matches!(
                binding.attempt.assignment,
                AssignmentKind::Child | AssignmentKind::Workspace
            )
    }) else {
        return Ok(None);
    };
    let Some(prior) = binding.attempt.completion_sequence.and_then(|sequence| {
        record
            .stamps
            .iter()
            .find(|stamp| stamp.sequence == sequence)
    }) else {
        return Ok(None);
    };
    let same_fact = match &proposed.fact {
        StampFact::RoleComplete { .. } => matches!(prior.fact, StampFact::RoleComplete { .. }),
        StampFact::DriftReviewed { .. } => {
            current_drift_replay(record, &proposed.fact, &proposed.actor) == Some(prior)
        }
        StampFact::PreparationVerdict {
            phase: crate::evidence::PreparationReview::PrdReview,
            ..
        } => {
            let latest_prd_review = record.stamps.iter().rev().find(|s| {
                matches!(
                    s.fact,
                    StampFact::PreparationVerdict {
                        phase: crate::evidence::PreparationReview::PrdReview,
                        ..
                    }
                )
            });
            let latest_prd_seq = record
                .artifact(artifact_names::PRD)
                .and_then(|a| a.versions.last())
                .map_or(0, |v| v.sequence);
            let latest_findings_seq = record
                .artifact(artifact_names::PRD_REVIEW_FINDINGS)
                .and_then(|a| a.versions.last())
                .map_or(0, |v| v.sequence);
            let latest_inv = crate::evidence::latest_invalidation_seq(
                &record.stamps,
                crate::evidence::PreparationReview::PrdReview,
            );
            prior.fact == proposed.fact
                && latest_prd_review.is_some_and(|s| s.sequence == prior.sequence)
                && prior.sequence > latest_prd_seq
                && prior.sequence > latest_findings_seq
                && latest_inv.is_none_or(|inv| prior.sequence > inv && latest_prd_seq > inv)
        }
        _ => prior.fact == proposed.fact,
    };
    if same_fact
        && prior.actor == proposed.actor
        && _attempts::matches_completion(binding, checkouts, cwd)?
    {
        Ok(Some(prior))
    } else {
        Ok(None)
    }
}

/// An identical verification disposition from the same actor replays the latest one.
fn record_only_replay<'r>(
    record: &'r TodoRecord,
    fact: &StampFact,
    actor: &Actor,
) -> Option<&'r StampRecord> {
    let StampFact::VerificationDisposition {
        disposition,
        commit,
        report,
        follow_up,
    } = fact
    else {
        return None;
    };
    let latest = record
        .stamps
        .iter()
        .rev()
        .find(|s| matches!(s.fact, StampFact::VerificationDisposition { .. }))?;
    let StampFact::VerificationDisposition {
        disposition: d,
        commit: c,
        report: r,
        follow_up: f,
    } = &latest.fact
    else {
        return None;
    };
    let same_follow_up = f.as_ref().map(|t| &t.id) == follow_up.as_ref().map(|t| &t.id);
    (d == disposition && c == commit && r == report && same_follow_up && &latest.actor == actor)
        .then_some(latest)
}

fn role_of(record: &TodoRecord, actor: &Actor) -> Option<instrukt_core::ids::RoleName> {
    let Actor::Session(session) = actor else {
        return None;
    };
    record
        .bindings
        .iter()
        .find(|b| b.session.as_ref() == Some(session))
        .map(|b| b.role.clone())
}

fn no_withdrawn(key: &str) -> WorkError {
    WorkError::refused(format!(
        "no withdrawn todo `{key}` within its recovery window"
    ))
}

fn unknown(s: &Session<'_>, slug: &TodoSlug) -> WorkError {
    s.absent(slug)
}

fn no_artifact(slug: &TodoSlug, name: &str) -> WorkError {
    WorkError::refused(format!(
        "`{slug}` has no artifact `{name}`; `instrukt todo artifacts list {slug}` shows its artifacts"
    ))
}

fn status_word(status: TodoStatus) -> &'static str {
    super::_envelope::status_name(status)
}

fn view(s: &Session<'_>, index: usize) -> TodoView {
    let item = &s.items[index];
    let record = item.record.clone();
    let prerequisites = record
        .after
        .iter()
        .map(|r| PrerequisiteView {
            slug: r.slug.clone(),
            status: s.record_by_id(&r.id).map(|p| p.status),
        })
        .collect();
    let expanded_prerequisites = super::_ports::expand(s, &record);
    let mut children: Vec<TodoRef> = s
        .items
        .iter()
        .map(|it| &it.record)
        .filter(|r| {
            r.group.as_ref().is_some_and(|g| g.id == record.id)
                && super::_graph::counts_as_member(r.status)
        })
        .map(TodoRecord::reference)
        .collect();
    children.sort_by(|a, b| a.slug.cmp(&b.slug).then_with(|| a.id.cmp(&b.id)));
    TodoView {
        record_status: super::_envelope::record_status(&record).as_str().to_owned(),
        reflection: s.status(index),
        issue: item.reflection.issue.map(|i| i.number),
        pull: item.reflection.pull,
        record,
        prerequisites,
        expanded_prerequisites,
        children,
    }
}

/// Readiness and dependency order: ready work first, each todo after its
/// prerequisites, then oldest first.
fn order(entries: Vec<ListEntry>) -> Vec<ListEntry> {
    let ids: BTreeMap<TodoId, usize> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.record.id.clone(), i))
        .collect();
    let mut remaining: Vec<usize> = (0..entries.len()).collect();
    remaining.sort_by_key(|&i| (!entries[i].ready, entries[i].record.created));
    let mut placed: BTreeSet<usize> = BTreeSet::new();
    let mut ordered = Vec::with_capacity(entries.len());
    while !remaining.is_empty() {
        let next = remaining
            .iter()
            .position(|&i| {
                entries[i]
                    .record
                    .after
                    .iter()
                    .filter_map(|r| ids.get(&r.id))
                    .all(|p| placed.contains(p))
            })
            .unwrap_or(0);
        let index = remaining.remove(next);
        placed.insert(index);
        ordered.push(index);
    }
    let mut slots: Vec<Option<ListEntry>> = entries.into_iter().map(Some).collect();
    ordered
        .into_iter()
        .filter_map(|i| slots.get_mut(i).and_then(Option::take))
        .collect()
}

/// Stamp attribution metadata carried into automatic build-entry hold and
/// release helpers so callers share one transaction boundary.
pub(super) struct WorkGateMeta {
    pub(super) actor: Actor,
    pub(super) now: jiff::Timestamp,
    pub(super) role: Option<RoleName>,
    pub(super) eval_fingerprint: Option<String>,
    pub(super) model: Option<ModelIdentity>,
    pub(super) model_provenance: ModelProvenance,
}

/// Lightweight projection of a record's artifacts for shared `evidence` helpers.
pub(super) fn artifact_histories(record: &TodoRecord) -> Vec<ArtifactHistory> {
    record
        .artifacts
        .iter()
        .map(|artifact| ArtifactHistory {
            name: artifact.name.clone(),
            versions: artifact
                .versions
                .iter()
                .map(|v| ArtifactVersion {
                    digest: v.digest.clone(),
                    writer: v.writer.clone(),
                    created: v.created,
                    derived_from: v.derived_from.clone(),
                    sequence: v.sequence,
                    grounding: v.grounding.clone(),
                })
                .collect(),
        })
        .collect()
}

/// Whether build entry must pause on an automatic build-entry hold under
/// `autostart`.
///
/// Tasks are never build-entry gated. When `autostart.allows(Work, kind)` is
/// true, build entry proceeds freely. Otherwise explicit `!autostart.work.allows(kind)`
/// gates every origin (runner, deliberate, direct CLI), while default manual mode
/// (`enabled: false`, `work.*: true`) gates only a runner-dispatched driver
/// (`native_placement.is_none()`).
pub(super) fn should_gate_build_entry(autostart: &AutostartConfig, record: &TodoRecord) -> bool {
    if record.kind == TodoKind::Task {
        return false;
    }
    let kind = record.kind.as_str();
    if autostart.allows(AutostartPhase::Work, kind) {
        return false;
    }
    if !autostart.work.allows(kind) {
        return true;
    }
    let active_driver = record.bindings.iter().rev().find(|b| {
        b.attempt.assignment == AssignmentKind::Driver && b.attempt.released_at.is_none()
    });
    active_driver.is_some_and(|b| b.attempt.native_placement.is_none())
}

/// Transitions a todo that already entered build-entry sign-off wait
/// (`IrreversibilityWait`) into an automatic build-entry hold (`WorkGateHeld`
/// and `on-hold`) once sign-off lands or irreversibility clears while
/// `runner.autostart.work` is disabled for its kind.
pub(super) fn place_work_gate_hold_after_sign_off(
    record: &mut TodoRecord,
    autostart: &AutostartConfig,
    irreversible_sign_off: bool,
    was_in_active_build: bool,
    meta: &WorkGateMeta,
) -> bool {
    if record.hold.is_some() || was_in_active_build {
        return false;
    }
    let histories = artifact_histories(record);
    if !crate::evidence::current_irreversibility_wait(&record.stamps, &histories) {
        return false;
    }
    let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
    if !crate::workflow::prd_approval_satisfied(&evidence)
        || crate::workflow::irreversibility_sign_off_owed(&evidence, irreversible_sign_off)
        || crate::evidence::work_gate_released(&record.stamps, &histories)
        || !should_gate_build_entry(autostart, record)
    {
        return false;
    }
    let plan = record
        .current_digest(artifact_names::IMPLEMENTATION_PLAN)
        .cloned();
    place_work_gate_hold(record, plan, meta);
    true
}

/// Places an automatic build-entry hold on `record`, records `WorkGateHeld`,
/// releases any open driver binding or role attempt, and clears the execution
/// claim.
pub(super) fn place_work_gate_hold(
    record: &mut TodoRecord,
    plan: Option<ContentDigest>,
    meta: &WorkGateMeta,
) {
    record.hold = Some(HoldRecord {
        source: HoldSource::Automatic,
        reason: format!(
            "prepared; work autostart disabled for {} — release hold to start build",
            record.kind
        ),
        needs_human: true,
        needs_human_by: meta.actor.clone(),
        needs_human_at: meta.now,
        by: meta.actor.clone(),
        at: meta.now,
    });
    let sequence = record.next_sequence();
    record.stamps.push(StampRecord {
        source_comment_key: None,
        fact: StampFact::WorkGateHeld { plan },
        at: meta.now,
        actor: meta.actor.clone(),
        model: meta.model.clone(),
        eval_fingerprint: meta.eval_fingerprint.clone(),
        role: meta.role.clone(),
        human_involved: None,
        sequence,
        model_provenance: meta.model_provenance,
    });
    for binding in &mut record.bindings {
        if binding.attempt.released_at.is_none()
            && (binding.attempt.assignment == AssignmentKind::Driver
                || binding.is_open_role_attempt())
        {
            binding.attempt.released_at = Some(meta.now);
        }
    }
    record.claim = None;
}

/// When an unmatched `WorkGateHeld` stands (strictly newer than any
/// `WorkGateReleased` and strictly newer than `latest_plan_invalidation_seq`),
/// appends a matching `WorkGateReleased` stamp in the same transaction.
pub(super) fn record_work_gate_release_if_held(record: &mut TodoRecord, meta: &WorkGateMeta) {
    let latest_gate = record.stamps.iter().rev().find(|stamp| {
        matches!(
            stamp.fact,
            StampFact::WorkGateHeld { .. } | StampFact::WorkGateReleased { .. }
        )
    });
    let Some(held_stamp) = latest_gate else {
        return;
    };
    let StampFact::WorkGateHeld { plan } = &held_stamp.fact else {
        return;
    };
    if crate::evidence::latest_plan_invalidation_seq(&record.stamps)
        .is_some_and(|inv| held_stamp.sequence <= inv)
    {
        return;
    }
    let plan = plan.clone();
    let sequence = record.next_sequence();
    record.stamps.push(StampRecord {
        source_comment_key: None,
        fact: StampFact::WorkGateReleased { plan },
        at: meta.now,
        actor: meta.actor.clone(),
        model: meta.model.clone(),
        eval_fingerprint: meta.eval_fingerprint.clone(),
        role: meta.role.clone().or_else(|| role_of(record, &meta.actor)),
        human_involved: None,
        sequence,
        model_provenance: meta.model_provenance,
    });
}

/// Refusal error naming the automatic build-entry hold and its release doors.
pub(super) fn work_gate_refusal(record: &TodoRecord) -> WorkError {
    WorkError::refused(format!(
        "`{}` is on automatic build-entry hold because `runner.autostart.work` is disabled for `{}`; release the hold with `instrukt todo update {} --release` or by removing the GitHub `on-hold` label to start build",
        record.slug, record.kind, record.slug
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::ContentDigest;
    use instrukt_core::ids::ProjectSlug;

    fn record(slug: &str, n: u8, after: &[&TodoRecord]) -> TodoRecord {
        TodoRecord {
            schema: SCHEMA,
            id: TodoId::parse(&format!("{n:02x}").repeat(16)).unwrap(),
            project: ProjectSlug::parse("demo").unwrap(),
            slug: TodoSlug::parse(slug).unwrap(),
            prior_slugs: Vec::new(),
            kind: TodoKind::Change,
            status: TodoStatus::Active,
            created: jiff::Timestamp::from_second(i64::from(n)).unwrap(),
            created_by: Actor::Person { name: "dev".into() },
            human_involved: None,
            revision: 1,
            sequence: 0,
            artifacts: Vec::new(),
            stamps: Vec::new(),
            claim: None,
            bindings: Vec::new(),
            hold: None,
            hold_history: Vec::new(),
            label_actions: Vec::new(),
            after: after.iter().map(|r| r.reference()).collect(),
            group: None,
            schedule: None,
            catch_up: CatchUp::Once,
            branch: None,
            delivery: None,
            removal: None,
        }
    }

    /// An artifact whose versions repeat `text`, holding content only where
    /// `held` says so, oldest first.
    fn repeated(text: &str, held: &[bool]) -> Artifact {
        Artifact {
            name: ArtifactName::new("log"),
            address: None,
            versions: held
                .iter()
                .enumerate()
                .map(|(i, held)| Version {
                    digest: digest_of(text),
                    writer: Actor::Person { name: "dev".into() },
                    created: jiff::Timestamp::UNIX_EPOCH,
                    derived_from: Vec::new(),
                    sequence: i as u64 + 1,
                    grounding: Default::default(),
                    remote: None,
                    content: held.then(|| text.to_owned()),
                })
                .collect(),
        }
    }

    #[test]
    fn a_digest_any_of_whose_versions_holds_its_content_is_answered_by_that_version() {
        let artifact = repeated("same", &[false, true]);
        let digest = digest_of("same");
        // The version that holds the content, whole: not the earlier repeat.
        assert_eq!(
            version_of(&artifact, digest.as_str()),
            Some(&artifact.versions[1])
        );
    }

    fn entry(record: TodoRecord, ready: bool) -> ListEntry {
        ListEntry {
            record,
            reflection: ReflectionStatus::Reflected,
            ready,
            claimed_on: None,
            phase: ListPhase::NotStarted,
            runs_on: None,
        }
    }

    #[test]
    fn listing_puts_ready_work_first_and_dependents_after_their_prerequisites() {
        let base = record("base", 3, &[]);
        let dependent = record("dependent", 1, &[&base]);
        let other = record("other", 2, &[]);
        let ordered = order(vec![
            entry(dependent.clone(), false),
            entry(other.clone(), true),
            entry(base.clone(), true),
        ]);
        let slugs: Vec<&str> = ordered.iter().map(|e| e.record.slug.as_str()).collect();
        assert_eq!(
            slugs,
            [
                other.slug.as_str(),
                base.slug.as_str(),
                dependent.slug.as_str()
            ]
        );
    }

    #[test]
    fn leaving_the_task_kind_with_a_task_plan_needs_force() {
        let mut task = record("nightly", 1, &[]);
        task.kind = TodoKind::Task;
        task.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::TASK_PLAN),
            address: None,
            versions: Vec::new(),
        });
        assert!(matches!(
            change_kind(&mut task.clone(), TodoKind::Change, false),
            Err(WorkError::Refused(_))
        ));
        change_kind(&mut task, TodoKind::Change, true).unwrap();
        assert_eq!(task.kind, TodoKind::Change);
    }

    #[test]
    fn a_started_implementation_keeps_its_kind() {
        let mut started = record("started", 1, &[]);
        started.stamps.push(StampRecord {
            source_comment_key: None,
            fact: StampFact::BuildStarted {
                base: CommitSha::parse(&"a".repeat(40)).unwrap(),
                plan: Some(ContentDigest::new("sha256:x")),
            },
            at: jiff::Timestamp::UNIX_EPOCH,
            actor: Actor::Person { name: "dev".into() },
            model: None,
            eval_fingerprint: None,
            role: None,
            human_involved: None,
            sequence: 0,
            model_provenance: Default::default(),
        });
        assert!(matches!(
            change_kind(&mut started, TodoKind::Bug, true),
            Err(WorkError::Refused(_))
        ));
    }

    fn drift_stamp(
        sequence: u64,
        artifact: &str,
        class: crate::evidence::DriftClass,
        actor: &Actor,
    ) -> StampRecord {
        StampRecord {
            source_comment_key: None,
            fact: StampFact::DriftReviewed {
                artifact: ArtifactName::new(artifact),
                class,
                reason: "assessed".into(),
                examined: ContentDigest::of("plan-v1"),
                grounding: Default::default(),
            },
            at: jiff::Timestamp::UNIX_EPOCH,
            actor: actor.clone(),
            model: None,
            eval_fingerprint: None,
            role: None,
            human_involved: None,
            sequence,
            model_provenance: Default::default(),
        }
    }

    fn artifact_with_seq(name: &str, sequence: u64) -> Artifact {
        Artifact {
            name: ArtifactName::new(name),
            address: None,
            versions: vec![Version {
                digest: ContentDigest::of(name),
                writer: Actor::Person { name: "dev".into() },
                created: jiff::Timestamp::UNIX_EPOCH,
                derived_from: Vec::new(),
                sequence,
                grounding: Default::default(),
                remote: None,
                content: None,
            }],
        }
    }

    #[test]
    fn current_drift_replay_returns_matching_latest_stamp_when_unrewritten() {
        let mut rec = record("demo", 1, &[]);
        let actor = Actor::Person { name: "dev".into() };
        rec.artifacts
            .push(artifact_with_seq(artifact_names::INPUT, 1));
        rec.artifacts
            .push(artifact_with_seq(artifact_names::IMPLEMENTATION_PLAN, 2));
        let stamp = drift_stamp(
            3,
            artifact_names::IMPLEMENTATION_PLAN,
            crate::evidence::DriftClass::Cosmetic,
            &actor,
        );
        rec.stamps.push(stamp.clone());
        assert_eq!(
            current_drift_replay(&rec, &stamp.fact, &actor).map(|s| s.sequence),
            Some(3)
        );
    }

    #[test]
    fn current_drift_replay_returns_none_after_upstream_artifact_rewrite() {
        let mut rec = record("demo", 1, &[]);
        let actor = Actor::Person { name: "dev".into() };
        rec.artifacts
            .push(artifact_with_seq(artifact_names::INPUT, 5));
        rec.artifacts
            .push(artifact_with_seq(artifact_names::IMPLEMENTATION_PLAN, 2));
        let stamp = drift_stamp(
            3,
            artifact_names::IMPLEMENTATION_PLAN,
            crate::evidence::DriftClass::Cosmetic,
            &actor,
        );
        rec.stamps.push(stamp.clone());
        assert!(current_drift_replay(&rec, &stamp.fact, &actor).is_none());
    }

    #[test]
    fn current_drift_replay_returns_none_after_target_artifact_rewrite() {
        let mut rec = record("demo", 1, &[]);
        let actor = Actor::Person { name: "dev".into() };
        rec.artifacts
            .push(artifact_with_seq(artifact_names::IMPLEMENTATION_PLAN, 5));
        let stamp = drift_stamp(
            3,
            artifact_names::IMPLEMENTATION_PLAN,
            crate::evidence::DriftClass::Cosmetic,
            &actor,
        );
        rec.stamps.push(stamp.clone());
        assert!(current_drift_replay(&rec, &stamp.fact, &actor).is_none());
    }

    #[test]
    fn current_drift_replay_returns_none_when_a_later_contrary_judgment_exists() {
        let mut rec = record("demo", 1, &[]);
        let actor = Actor::Person { name: "dev".into() };
        let cosmetic = drift_stamp(
            3,
            artifact_names::IMPLEMENTATION_PLAN,
            crate::evidence::DriftClass::Cosmetic,
            &actor,
        );
        let substantive = drift_stamp(
            4,
            artifact_names::IMPLEMENTATION_PLAN,
            crate::evidence::DriftClass::Substantive,
            &actor,
        );
        rec.stamps.push(cosmetic.clone());
        rec.stamps.push(substantive);
        assert!(current_drift_replay(&rec, &cosmetic.fact, &actor).is_none());
    }

    #[test]
    fn prior_owned_for_version_ignores_judgments_predating_artifact_rewrite() {
        let mut rec = record("demo", 1, &[]);
        let actor = Actor::Person { name: "dev".into() };
        let old_owned = instrukt_core::ids::SnippetId::parse("project/demo/policy/old").unwrap();
        let cur_owned = instrukt_core::ids::SnippetId::parse("project/demo/policy/cur").unwrap();
        rec.stamps.push(StampRecord {
            source_comment_key: None,
            fact: StampFact::DriftReviewed {
                artifact: ArtifactName::new(artifact_names::IMPLEMENTATION_PLAN),
                class: crate::evidence::DriftClass::Cosmetic,
                reason: "prior version".into(),
                examined: ContentDigest::of("plan-v1"),
                grounding: crate::evidence::Grounding {
                    owned_snippets: vec![crate::evidence::SnippetDigest {
                        id: old_owned,
                        digest: Some(ContentDigest::of("parent")),
                    }],
                    ..Default::default()
                },
            },
            at: jiff::Timestamp::UNIX_EPOCH,
            actor,
            model: None,
            eval_fingerprint: None,
            role: None,
            human_involved: None,
            sequence: 3,
            model_provenance: Default::default(),
        });
        rec.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::IMPLEMENTATION_PLAN),
            address: None,
            versions: vec![Version {
                digest: ContentDigest::of("plan-v2"),
                writer: Actor::Person { name: "dev".into() },
                created: jiff::Timestamp::UNIX_EPOCH,
                derived_from: Vec::new(),
                sequence: 5,
                grounding: crate::evidence::Grounding {
                    owned_snippets: vec![crate::evidence::SnippetDigest {
                        id: cur_owned.clone(),
                        digest: Some(ContentDigest::of("cur")),
                    }],
                    ..Default::default()
                },
                remote: None,
                content: None,
            }],
        });
        assert_eq!(
            prior_owned_for_version(
                &rec,
                &ArtifactName::new(artifact_names::IMPLEMENTATION_PLAN)
            ),
            vec![cur_owned]
        );
    }

    fn driver_binding(deliberate: bool) -> super::super::Binding {
        let session = instrukt_core::ids::SessionRef::parse("t3:orch-1").unwrap();
        let placement = deliberate.then(|| super::_attempts::DriverPlacement {
            title: "todo-orchestrator · demo".into(),
            session: session.clone(),
            key: "instrukt:todo:demo/id:todo-orchestrator:1".into(),
            worktree: std::path::PathBuf::from("/tmp/wt"),
            branch: "demo/work".into(),
            head: CommitSha::parse(&"a".repeat(40)).unwrap(),
            source: "native".into(),
        });
        super::super::Binding {
            role: RoleName::parse("todo-orchestrator").unwrap(),
            session: Some(session),
            worktree: Some(std::path::PathBuf::from("/tmp/wt")),
            attempt: super::super::Attempt {
                assignment: AssignmentKind::Driver,
                native_placement: placement,
                number: 1,
                semantic_key: "instrukt:todo:demo/id:todo-orchestrator:1".into(),
                ..Default::default()
            },
        }
    }

    fn gate_meta() -> WorkGateMeta {
        WorkGateMeta {
            actor: Actor::Person { name: "dev".into() },
            now: jiff::Timestamp::from_second(1_800_000_000).unwrap(),
            role: None,
            eval_fingerprint: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
        }
    }

    #[test]
    fn should_gate_build_entry_allows_direct_cli_under_default_manual_mode() {
        let manual = AutostartConfig::default();
        let direct = record("demo", 1, &[]);
        assert!(!should_gate_build_entry(&manual, &direct));
    }

    #[test]
    fn should_gate_build_entry_allows_deliberate_orchestrator_under_default_manual_mode() {
        let manual = AutostartConfig::default();
        let mut deliberate = record("demo", 2, &[]);
        deliberate.bindings.push(driver_binding(true));
        assert!(!should_gate_build_entry(&manual, &deliberate));
    }

    #[test]
    fn should_gate_build_entry_gates_deliberate_orchestrator_when_work_enabled_is_false() {
        let cfg = AutostartConfig {
            enabled: false,
            work: instrukt_core::config::AutostartPhaseConfig {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut deliberate = record("demo", 1, &[]);
        deliberate.bindings.push(driver_binding(true));
        assert!(should_gate_build_entry(&cfg, &deliberate));
    }

    #[test]
    fn should_gate_build_entry_gates_explicit_work_kind_false() {
        let cfg = AutostartConfig {
            enabled: true,
            work: instrukt_core::config::AutostartPhaseConfig {
                change: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let rec = record("demo", 1, &[]);
        assert!(should_gate_build_entry(&cfg, &rec));
    }

    #[test]
    fn should_gate_build_entry_gates_runner_driver_when_master_disabled_mid_flight() {
        let cfg = AutostartConfig::default();
        let mut rec = record("demo", 1, &[]);
        rec.bindings.push(driver_binding(false));
        assert!(should_gate_build_entry(&cfg, &rec));
    }

    #[test]
    fn should_gate_build_entry_never_gates_tasks() {
        let cfg = AutostartConfig {
            enabled: true,
            work: instrukt_core::config::AutostartPhaseConfig {
                enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut rec = record("nightly", 1, &[]);
        rec.kind = TodoKind::Task;
        assert!(!should_gate_build_entry(&cfg, &rec));
    }

    #[test]
    fn record_work_gate_release_appends_for_unmatched_valid_work_gate_held() {
        let meta = gate_meta();
        let plan = ContentDigest::of("plan-v1");
        let mut rec = record("demo", 1, &[]);
        rec.sequence = 5;
        place_work_gate_hold(&mut rec, Some(plan.clone()), &meta);
        record_work_gate_release_if_held(&mut rec, &meta);
        assert!(matches!(
            rec.stamps.last().map(|s| &s.fact),
            Some(StampFact::WorkGateReleased { plan: Some(p) }) if p == &plan
        ));
    }

    #[test]
    fn place_work_gate_hold_releases_open_role_attempt_alongside_driver_and_claim() {
        let meta = gate_meta();
        let plan = ContentDigest::of("plan-v1");
        let mut rec = record("demo", 1, &[]);
        rec.sequence = 5;
        rec.bindings.push(driver_binding(false));
        rec.bindings.push(super::super::Binding {
            role: RoleName::parse("builder").unwrap(),
            session: None,
            worktree: Some(std::path::PathBuf::from("/tmp/wt")),
            attempt: super::super::Attempt {
                assignment: AssignmentKind::Workspace,
                semantic_key: "instrukt:todo:demo/1:builder:1".into(),
                number: 1,
                ..Default::default()
            },
        });
        rec.claim = Some(super::super::Claim {
            machine: instrukt_core::machine::MachineId::parse("0123456789abcdef").unwrap(),
            session: Some(instrukt_core::ids::SessionRef::parse("t3:orch-1").unwrap()),
            at: jiff::Timestamp::UNIX_EPOCH,
        });

        place_work_gate_hold(&mut rec, Some(plan.clone()), &meta);

        assert_eq!(
            rec.hold.as_ref().map(|h| &h.source),
            Some(&HoldSource::Automatic)
        );
        assert!(rec.claim.is_none());
        assert!(
            !rec.bindings
                .iter()
                .any(super::super::Binding::is_open_role_attempt),
            "automatic build-entry hold must leave no dangling open role attempt"
        );
        assert!(
            rec.bindings
                .iter()
                .all(|b| b.attempt.released_at == Some(meta.now))
        );
        assert!(matches!(
            rec.stamps.last().map(|s| &s.fact),
            Some(StampFact::WorkGateHeld { plan: Some(p) }) if p == &plan
        ));
    }

    #[test]
    fn record_work_gate_release_is_noop_without_work_gate_held() {
        let meta = gate_meta();
        let mut manual = record("manual", 2, &[]);
        record_work_gate_release_if_held(&mut manual, &meta);
        assert!(manual.stamps.is_empty());
    }

    #[test]
    fn record_work_gate_release_is_noop_when_kickback_invalidated_work_gate_held() {
        let meta = gate_meta();
        let plan = ContentDigest::of("plan-v1");
        let mut kicked = record("kicked", 3, &[]);
        kicked.sequence = 5;
        place_work_gate_hold(&mut kicked, Some(plan.clone()), &meta);
        let seq = kicked.next_sequence();
        kicked.stamps.push(StampRecord {
            source_comment_key: None,
            fact: StampFact::Kickback {
                reason: "replan".into(),
                input: ContentDigest::of("input"),
                invalidated_plan: Some(plan),
                invalidated_reviews: crate::evidence::plan_review_only(),
            },
            at: meta.now,
            actor: meta.actor.clone(),
            model: None,
            eval_fingerprint: None,
            role: None,
            human_involved: None,
            sequence: seq,
            model_provenance: ModelProvenance::OutsideSession,
        });
        let before = kicked.stamps.len();
        record_work_gate_release_if_held(&mut kicked, &meta);
        assert_eq!(kicked.stamps.len(), before);
    }

    fn work_fixture(
        autostart_yaml: &str,
    ) -> (tempfile::TempDir, Work, ProjectRef, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home_dir = dir.path().join("home");
        let repo_dir = dir.path().join("repo");
        std::fs::create_dir_all(home_dir.join(".instrukt")).unwrap();
        std::fs::create_dir_all(&repo_dir).unwrap();
        static T3_DECL: instrukt_core::config::RuntimeDeclaration =
            instrukt_core::config::RuntimeDeclaration {
                name: "t3",
                purges_threads: false,
                worktree_create: true,
                worktree_attach: true,
                cold_text_source: true,
                link: false,
                notify: false,
                unattended_agent_selection: false,
                native_capabilities: instrukt_core::config::NativeCapabilities {
                    shared_delegation: true,
                    worktree_attach: true,
                    agent_selection: true,
                },
                turn_files: None,
                shipped_yaml: "",
                legacy_history_normalizer: None,
            };
        static DECLS: [&instrukt_core::config::RuntimeDeclaration; 1] = [&T3_DECL];
        instrukt_core::config::install_runtime_declarations(&DECLS);

        struct TestCaller;
        impl instrukt_core::interfaces::CallerIdentityLookup for TestCaller {
            fn lookup_caller(
                &self,
                _env: &instrukt_core::config::Env,
            ) -> Option<instrukt_core::interfaces::CallerIdentity> {
                Some(instrukt_core::interfaces::CallerIdentity {
                    session: instrukt_core::ids::SessionRef::parse("t3:orch-1").unwrap(),
                    agent: None,
                })
            }
            fn caller_variables(&self) -> &'static [&'static str] {
                &["T3CODE_THREAD_ID"]
            }
        }

        std::fs::write(
            home_dir.join(".instrukt/instrukt.yaml"),
            format!(
                "schema_version: {}\nmodules:\n  todos: true\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\nrunner:\n  runtime: t3\n  autostart:\n{autostart_yaml}",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        std::fs::write(
            repo_dir.join("instrukt.yaml"),
            format!(
                "schema_version: {}\nproject: demo\ngithub:\n  repository: acme/demo\n",
                instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        )
        .unwrap();
        instrukt_test_support::repo::git(&repo_dir, ["init", "-q", "-b", "main"]).unwrap();
        std::fs::write(repo_dir.join("README.md"), "hi\n").unwrap();
        instrukt_test_support::repo::git(&repo_dir, ["add", "README.md"]).unwrap();
        instrukt_test_support::repo::git(&repo_dir, ["commit", "-q", "-m", "init"]).unwrap();
        let home = instrukt_core::home::Home::at_user_home(home_dir);
        let env = instrukt_core::config::Env::from_pairs([
            ("T3CODE_THREAD_ID", "orch-1"),
            ("GIT_AUTHOR_NAME", "Dev"),
        ])
        .with_caller(&TestCaller);
        let work = Work::new(
            home,
            env,
            std::sync::Arc::new(|| jiff::Timestamp::from_second(1_800_000_000).unwrap()),
            instrukt_runtime::RuntimeRegistry::default(),
        );
        let project = ProjectRef {
            slug: ProjectSlug::parse("demo").unwrap(),
            root: repo_dir.clone(),
        };
        (dir, work, project, repo_dir)
    }

    #[test]
    fn build_started_retriggers_automatic_hold_after_kickback() {
        let (_dir, work, project, repo_dir) = work_fixture(
            "    enabled: true\n    prep: {enabled: true}\n    work: {enabled: false}\n",
        );
        let slug = TodoSlug::parse("replan-item").unwrap();
        work.create(
            &project,
            CreateRequest {
                slug: slug.clone(),
                content: "Initial intent.".into(),
                kind: TodoKind::Change,
                icebox: false,
                after: Vec::new(),
                group: None,
                schedule: None,
                catch_up: None,
                human_involved: None,
                hold: None,
            },
        )
        .unwrap();
        // Build entry triggers automatic build-entry hold when autostart.work is off.
        assert!(
            work.stamp(
                &project,
                &slug,
                &StampRequest::BuildStarted,
                &repo_dir,
                None,
            )
            .is_err()
        );
        let view = work
            .show(
                &project,
                &TodoAddress {
                    slug: slug.clone(),
                    identity: None,
                },
            )
            .unwrap();
        assert!(view.record.hold.is_some());
        assert!(view.record.claim.is_none());

        // Release hold -> BuildStarted -> Kickback -> next BuildStarted re-triggers hold.
        work.update(
            &project,
            &slug,
            UpdateRequest {
                release: true,
                ..Default::default()
            },
            None,
        )
        .unwrap();
        work.stamp(
            &project,
            &slug,
            &StampRequest::BuildStarted,
            &repo_dir,
            None,
        )
        .unwrap();
        work.stamp(
            &project,
            &slug,
            &StampRequest::Kickback {
                reason: "scope shifted".into(),
            },
            &repo_dir,
            None,
        )
        .unwrap();
        assert!(
            work.stamp(
                &project,
                &slug,
                &StampRequest::BuildStarted,
                &repo_dir,
                None,
            )
            .is_err()
        );
        let view = work
            .show(
                &project,
                &TodoAddress {
                    slug,
                    identity: None,
                },
            )
            .unwrap();
        assert_eq!(
            view.record.hold.as_ref().map(|h| &h.source),
            Some(&HoldSource::Automatic)
        );
        assert!(matches!(
            view.record.stamps.last().map(|s| &s.fact),
            Some(StampFact::WorkGateHeld { plan: None })
        ));
    }

    #[test]
    fn build_started_refuses_without_overwriting_existing_manual_hold() {
        let (_dir, work, project, repo_dir) = work_fixture(
            "    enabled: true\n    prep: {enabled: true}\n    work: {enabled: false}\n",
        );
        let slug = TodoSlug::parse("held-item").unwrap();
        work.create(
            &project,
            CreateRequest {
                slug: slug.clone(),
                content: "Wait for vendor.".into(),
                kind: TodoKind::Change,
                icebox: false,
                after: Vec::new(),
                group: None,
                schedule: None,
                catch_up: None,
                human_involved: None,
                hold: Some(ManualHold {
                    reason: "waiting on vendor reply".into(),
                    needs_human: true,
                }),
            },
        )
        .unwrap();
        work.write_artifact(
            &project,
            &slug,
            artifact_names::IMPLEMENTATION_PLAN,
            "Plan v1",
        )
        .unwrap();
        let original_hold = work
            .show(
                &project,
                &TodoAddress {
                    slug: slug.clone(),
                    identity: None,
                },
            )
            .unwrap()
            .record
            .hold;
        let err = work
            .stamp(
                &project,
                &slug,
                &StampRequest::BuildStarted,
                &repo_dir,
                None,
            )
            .unwrap_err();
        assert!(matches!(err, WorkError::Refused(_)));
        let view = work
            .show(
                &project,
                &TodoAddress {
                    slug,
                    identity: None,
                },
            )
            .unwrap();
        assert_eq!(view.record.hold, original_hold);
        assert!(
            !view
                .record
                .stamps
                .iter()
                .any(|s| matches!(s.fact, StampFact::WorkGateHeld { .. }))
        );
    }

    #[test]
    fn build_started_requires_prd_approval_before_automatic_hold() {
        let (_dir, work, project, repo_dir) = work_fixture(
            "    enabled: true\n    prep: {enabled: true}\n    work: {enabled: false}\n",
        );
        let slug = TodoSlug::parse("feat-item").unwrap();
        work.create(
            &project,
            CreateRequest {
                slug: slug.clone(),
                content: "New feature.".into(),
                kind: TodoKind::Feature,
                icebox: false,
                after: Vec::new(),
                group: None,
                schedule: None,
                catch_up: None,
                human_involved: None,
                hold: None,
            },
        )
        .unwrap();
        work.write_artifact(&project, &slug, artifact_names::PRD, "PRD v1")
            .unwrap();
        work.write_artifact(
            &project,
            &slug,
            artifact_names::IMPLEMENTATION_PLAN,
            "Plan v1",
        )
        .unwrap();

        let err_stamp = work
            .stamp(
                &project,
                &slug,
                &StampRequest::BuildStarted,
                &repo_dir,
                None,
            )
            .unwrap_err();
        assert!(matches!(err_stamp, WorkError::Refused(_)));
        // Refusal must not place an automatic build-entry hold before PRD approval.
        let view = work
            .show(
                &project,
                &TodoAddress {
                    slug,
                    identity: None,
                },
            )
            .unwrap();
        assert!(view.record.hold.is_none());
        assert!(
            !view
                .record
                .stamps
                .iter()
                .any(|s| matches!(s.fact, StampFact::WorkGateHeld { .. }))
        );
    }

    #[test]
    fn build_started_places_automatic_hold_and_releases_claim_for_fast_track_bug_when_work_disabled()
     {
        let (_dir, work, project, repo_dir) = work_fixture(
            "    enabled: true\n    prep: {enabled: true}\n    work: {enabled: false}\n",
        );
        let slug = TodoSlug::parse("fast-bug").unwrap();
        work.create(
            &project,
            CreateRequest {
                slug: slug.clone(),
                content: "Small bug.".into(),
                kind: TodoKind::Bug,
                icebox: false,
                after: Vec::new(),
                group: None,
                schedule: None,
                catch_up: None,
                human_involved: None,
                hold: None,
            },
        )
        .unwrap();
        let caller = instrukt_core::ids::SessionRef::parse("t3:orch-1").unwrap();
        instrukt_runner::interfaces::Claims::record_claim(
            &work,
            &project,
            &slug,
            &instrukt_runner::interfaces::Claimant::Session(caller),
        )
        .unwrap();
        let err = work
            .stamp(
                &project,
                &slug,
                &StampRequest::BuildStarted,
                &repo_dir,
                None,
            )
            .unwrap_err();
        assert!(matches!(err, WorkError::Refused(_)));
        let view = work
            .show(
                &project,
                &TodoAddress {
                    slug,
                    identity: None,
                },
            )
            .unwrap();
        assert_eq!(
            view.record.hold.as_ref().map(|h| &h.source),
            Some(&HoldSource::Automatic)
        );
        assert!(view.record.claim.is_none());
        assert!(matches!(
            view.record.stamps.last().map(|s| &s.fact),
            Some(StampFact::WorkGateHeld { plan: None })
        ));
    }

    #[test]
    fn place_work_gate_hold_after_sign_off_defers_until_sign_off_clears_irreversibility_wait() {
        let mut autostart = AutostartConfig {
            enabled: true,
            ..AutostartConfig::default()
        };
        autostart.work.enabled = false;
        let meta = WorkGateMeta {
            actor: Actor::Person { name: "dev".into() },
            now: jiff::Timestamp::UNIX_EPOCH,
            role: None,
            eval_fingerprint: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
        };

        let mut rec = record("gate-item", 1, &[]);
        let plan_digest = ContentDigest::of("Plan v1");
        rec.artifacts.push(super::super::_model::Artifact {
            name: crate::evidence::ArtifactName::new(artifact_names::IMPLEMENTATION_PLAN),
            address: None,
            versions: vec![super::super::_model::Version {
                digest: plan_digest,
                writer: Actor::Person { name: "dev".into() },
                created: jiff::Timestamp::UNIX_EPOCH,
                derived_from: Vec::new(),
                sequence: 1,
                grounding: crate::evidence::Grounding::default(),
                remote: None,
                content: Some("Plan v1".into()),
            }],
        });
        let prep_digest = crate::evidence::preparation_digest(&artifact_histories(&rec)).unwrap();
        rec.stamps.push(StampRecord {
            sequence: 2,
            fact: StampFact::Irreversibility {
                irreversible: true,
                reason: "drops column".into(),
            },
            at: jiff::Timestamp::UNIX_EPOCH,
            actor: Actor::Person { name: "dev".into() },
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        rec.stamps.push(StampRecord {
            sequence: 3,
            fact: StampFact::IrreversibilityWait {
                target: prep_digest.clone(),
            },
            at: jiff::Timestamp::UNIX_EPOCH,
            actor: Actor::Person { name: "dev".into() },
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        rec.sequence = 3;

        // While irreversibility sign-off is owed, WorkGateHeld must be suppressed.
        assert!(!place_work_gate_hold_after_sign_off(
            &mut rec, &autostart, true, false, &meta
        ));
        assert!(rec.hold.is_none());

        // Once human sign-off is recorded, build-entry hold transitions cleanly.
        rec.stamps.push(StampRecord {
            sequence: 4,
            fact: StampFact::Approval {
                gate: crate::evidence::ApprovalGate::Irreversibility,
                by: crate::evidence::ApprovedBy::Human,
                target: prep_digest,
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            at: jiff::Timestamp::UNIX_EPOCH,
            actor: Actor::Person { name: "dev".into() },
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        rec.sequence = 4;

        assert!(place_work_gate_hold_after_sign_off(
            &mut rec, &autostart, true, false, &meta
        ));
        assert_eq!(
            rec.hold.as_ref().map(|h| &h.source),
            Some(&HoldSource::Automatic)
        );
        assert_eq!(rec.hold.as_ref().map(|h| h.needs_human), Some(true));
        assert!(matches!(
            rec.stamps.last().map(|s| &s.fact),
            Some(StampFact::WorkGateHeld { plan: Some(_) })
        ));
    }

    fn approved_task_fixture(
        slug_str: &str,
        schedule: Option<TaskSchedule>,
    ) -> (
        tempfile::TempDir,
        Work,
        ProjectRef,
        std::path::PathBuf,
        TodoSlug,
        instrukt_runner::interfaces::AuthorizedTaskPlan,
    ) {
        let (dir, work, project, repo_dir) = work_fixture("    enabled: true\n");
        let slug = TodoSlug::parse(slug_str).unwrap();
        work.create(
            &project,
            CreateRequest {
                slug: slug.clone(),
                content: "Task intent\n".into(),
                kind: TodoKind::Task,
                icebox: false,
                after: vec![],
                group: None,
                schedule,
                catch_up: None,
                human_involved: None,
                hold: None,
            },
        )
        .unwrap();
        work.write_artifact(&project, &slug, artifact_names::TASK_PLAN, "Plan v1\n")
            .unwrap();
        work.stamp(
            &project,
            &slug,
            &StampRequest::Approval {
                gate: crate::evidence::ApprovalGate::Task,
                reasoning: None,
            },
            &repo_dir,
            None,
        )
        .unwrap();
        let addr = TodoAddress {
            slug: slug.clone(),
            identity: None,
        };
        let plan = crate::workflow::authorized_task_plan(&crate::work::_ports::to_evidence(
            work.show(&project, &addr).unwrap().record,
            vec![],
        ))
        .expect("authorized plan");
        (dir, work, project, repo_dir, slug, plan)
    }

    #[test]
    fn reserve_task_run_is_idempotent_for_matching_occurrence_and_plan() {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::{
            SessionBindings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (_dir, work, project, _repo_dir, slug, plan) =
            approved_task_fixture("send-invoice", None);
        let req = TaskRunReservationRequest {
            occurrence: jiff::Timestamp::from_second(1_800_000_000).unwrap(),
            writer: SessionRef::parse("t3:orch-1").unwrap(),
            role: RoleName::parse("task-preparer").unwrap(),
            plan,
            timing_basis: TaskTimingBasis::Unscheduled,
        };
        let first = work.reserve_task_run(&project, &slug, &req).unwrap();
        let second = work.reserve_task_run(&project, &slug, &req).unwrap();
        assert_eq!(first.key, second.key);
    }

    fn complete_task_occurrence(
        work: &Work,
        project: &ProjectRef,
        repo_dir: &std::path::Path,
        slug: &TodoSlug,
        plan: instrukt_runner::interfaces::AuthorizedTaskPlan,
        timing_basis: instrukt_runner::interfaces::TaskTimingBasis,
        occ: jiff::Timestamp,
    ) -> (
        instrukt_core::ids::SessionRef,
        instrukt_runner::interfaces::ReservedTaskRun,
    ) {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::{
            SessionBindings, TaskFirings, TaskRunReservationRequest,
        };

        let writer = SessionRef::parse("t3:orch-1").unwrap();
        let res = work
            .reserve_task_run(
                project,
                slug,
                &TaskRunReservationRequest {
                    occurrence: occ,
                    writer: writer.clone(),
                    role: RoleName::parse("task-preparer").unwrap(),
                    plan,
                    timing_basis,
                },
            )
            .unwrap();
        work.record_firing_started(project, slug, occ, &writer)
            .unwrap();
        work.stamp(
            project,
            slug,
            &StampRequest::TaskOutcome {
                result: crate::evidence::TaskResult::Success,
                reason: None,
                occurrence: Some(occ),
            },
            repo_dir,
            None,
        )
        .unwrap();
        (writer, res)
    }

    #[test]
    fn approved_task_refuses_foreign_session_claim() {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::{
            Claimant, Claims, SessionBindings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (_dir, work, project, _repo_dir, slug, plan) =
            approved_task_fixture("send-invoice", None);
        let writer = SessionRef::parse("t3:orch-1").unwrap();
        let foreign = SessionRef::parse("t3:other-session").unwrap();
        work.reserve_task_run(
            &project,
            &slug,
            &TaskRunReservationRequest {
                occurrence: jiff::Timestamp::from_second(1_800_000_000).unwrap(),
                writer,
                role: RoleName::parse("task-preparer").unwrap(),
                plan,
                timing_basis: TaskTimingBasis::Unscheduled,
            },
        )
        .unwrap();
        assert!(
            work.record_claim(&project, &slug, &Claimant::Session(foreign))
                .is_err()
        );
    }

    #[test]
    fn approved_task_refuses_dispatch_replacement() {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::{
            SessionBindings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (_dir, work, project, _repo_dir, slug, plan) =
            approved_task_fixture("send-invoice", None);
        let writer = SessionRef::parse("t3:orch-1").unwrap();
        let res = work
            .reserve_task_run(
                &project,
                &slug,
                &TaskRunReservationRequest {
                    occurrence: jiff::Timestamp::from_second(1_800_000_000).unwrap(),
                    writer: writer.clone(),
                    role: RoleName::parse("task-preparer").unwrap(),
                    plan,
                    timing_basis: TaskTimingBasis::Unscheduled,
                },
            )
            .unwrap();
        assert!(
            work.check_dispatch_replacement(&project, &res.key, &writer)
                .is_err()
        );
    }

    #[test]
    fn cancel_unsent_task_run_allows_re_reserving_same_occurrence_after_reapproval() {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::{
            SessionBindings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (_dir, work, project, repo_dir, slug, plan1) =
            approved_task_fixture("send-invoice", None);
        let writer = SessionRef::parse("t3:orch-1").unwrap();
        let role = RoleName::parse("task-preparer").unwrap();
        let occ = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        let res1 = work
            .reserve_task_run(
                &project,
                &slug,
                &TaskRunReservationRequest {
                    occurrence: occ,
                    writer: writer.clone(),
                    role: role.clone(),
                    plan: plan1,
                    timing_basis: TaskTimingBasis::Unscheduled,
                },
            )
            .unwrap();
        assert!(
            work.cancel_unsent_task_run(&project, &slug, &res1.key, "superseded plan")
                .unwrap()
        );
        work.write_artifact(&project, &slug, artifact_names::TASK_PLAN, "Plan v2\n")
            .unwrap();
        work.stamp(
            &project,
            &slug,
            &StampRequest::Approval {
                gate: crate::evidence::ApprovalGate::Task,
                reasoning: None,
            },
            &repo_dir,
            None,
        )
        .unwrap();
        let addr = TodoAddress {
            slug: slug.clone(),
            identity: None,
        };
        let plan2 = crate::workflow::authorized_task_plan(&crate::work::_ports::to_evidence(
            work.show(&project, &addr).unwrap().record,
            vec![],
        ))
        .expect("authorized plan v2");
        let res2 = work
            .reserve_task_run(
                &project,
                &slug,
                &TaskRunReservationRequest {
                    occurrence: occ,
                    writer,
                    role,
                    plan: plan2,
                    timing_basis: TaskTimingBasis::Unscheduled,
                },
            )
            .unwrap();
        assert_eq!(res2.key, res1.key);
    }

    #[test]
    fn early_preparer_start_converges_idempotently_with_record_firing_started() {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::{
            SessionBindings, TaskFirings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (_dir, work, project, repo_dir, slug, plan) =
            approved_task_fixture("send-invoice", None);
        let writer = SessionRef::parse("t3:orch-1").unwrap();
        let occ = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        work.reserve_task_run(
            &project,
            &slug,
            &TaskRunReservationRequest {
                occurrence: occ,
                writer: writer.clone(),
                role: RoleName::parse("task-preparer").unwrap(),
                plan,
                timing_basis: TaskTimingBasis::Unscheduled,
            },
        )
        .unwrap();
        work.stamp(
            &project,
            &slug,
            &StampRequest::TaskFiringStarted {
                occurrence: Some(occ),
            },
            &repo_dir,
            None,
        )
        .unwrap();
        work.record_firing_started(&project, &slug, occ, &writer)
            .unwrap();
        let addr = TodoAddress {
            slug,
            identity: None,
        };
        let started_count = work
            .show(&project, &addr)
            .unwrap()
            .record
            .stamps
            .iter()
            .filter(|s| matches!(s.fact, StampFact::TaskFiringStarted { .. }))
            .count();
        assert_eq!(started_count, 1, "converged start must not duplicate stamp");
    }

    #[test]
    fn one_off_task_outcome_delivers_without_commit_and_releases_claim() {
        use instrukt_runner::interfaces::TaskTimingBasis;

        let (_dir, work, project, repo_dir, slug, plan) =
            approved_task_fixture("send-invoice", None);
        let occ = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        let (_writer, res) = complete_task_occurrence(
            &work,
            &project,
            &repo_dir,
            &slug,
            plan,
            TaskTimingBasis::Unscheduled,
            occ,
        );
        let delivered_addr = TodoAddress {
            slug,
            identity: Some(res.todo_id.as_str().to_owned()),
        };
        let done = work.show(&project, &delivered_addr).unwrap().record;
        assert_eq!(done.status, TodoStatus::Delivered);
        assert!(done.delivery.is_none(), "no invented git delivery commit");
        assert!(done.claim.is_none());
        assert!(
            done.bindings
                .iter()
                .all(|b| b.attempt.released_at.is_some())
        );
    }

    #[test]
    fn late_firing_start_after_one_off_task_outcome_is_refused() {
        use instrukt_runner::interfaces::{TaskFirings, TaskTimingBasis};

        let (_dir, work, project, repo_dir, slug, plan) =
            approved_task_fixture("send-invoice", None);
        let occ = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        let (writer, _res) = complete_task_occurrence(
            &work,
            &project,
            &repo_dir,
            &slug,
            plan,
            TaskTimingBasis::Unscheduled,
            occ,
        );
        assert!(
            work.record_firing_started(&project, &slug, occ, &writer)
                .is_err()
        );
    }

    #[test]
    fn started_task_occurrence_cannot_be_cancelled_as_unsent() {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::{
            CronExpr, SessionBindings, TaskFirings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (_dir, work, project, _repo_dir, slug, plan) = approved_task_fixture(
            "hourly-check",
            Some(TaskSchedule::Cron(CronExpr::parse("0 * * * *").unwrap())),
        );
        let writer = SessionRef::parse("t3:orch-1").unwrap();
        let occ1 = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        let res1 = work
            .reserve_task_run(
                &project,
                &slug,
                &TaskRunReservationRequest {
                    occurrence: occ1,
                    writer: writer.clone(),
                    role: RoleName::parse("task-preparer").unwrap(),
                    plan,
                    timing_basis: TaskTimingBasis::Cron,
                },
            )
            .unwrap();
        work.record_firing_started(&project, &slug, occ1, &writer)
            .unwrap();
        assert!(
            !work
                .cancel_unsent_task_run(&project, &slug, &res1.key, "too late")
                .unwrap()
        );
    }

    #[test]
    fn a_finished_one_off_task_leaves_no_reservation_to_retire() {
        use instrukt_runner::interfaces::{SessionBindings, TaskTimingBasis};

        let (_dir, work, project, repo_dir, slug, plan) =
            approved_task_fixture("send-invoice", None);
        let (_writer, reserved) = complete_task_occurrence(
            &work,
            &project,
            &repo_dir,
            &slug,
            plan,
            TaskTimingBasis::Unscheduled,
            jiff::Timestamp::from_second(1_800_000_000).unwrap(),
        );
        assert!(
            work.cancel_unsent_task_run(&project, &slug, &reserved.key, "no longer active")
                .unwrap()
        );
    }

    #[test]
    fn a_finished_occurrence_of_a_recurring_task_leaves_no_reservation_to_retire() {
        use instrukt_runner::interfaces::{CronExpr, SessionBindings, TaskTimingBasis};

        let (_dir, work, project, repo_dir, slug, plan) = approved_task_fixture(
            "hourly-check",
            Some(TaskSchedule::Cron(CronExpr::parse("0 * * * *").unwrap())),
        );
        let (_writer, reserved) = complete_task_occurrence(
            &work,
            &project,
            &repo_dir,
            &slug,
            plan,
            TaskTimingBasis::Cron,
            jiff::Timestamp::from_second(1_800_000_000).unwrap(),
        );
        assert!(
            work.cancel_unsent_task_run(&project, &slug, &reserved.key, "outcome recorded")
                .unwrap()
        );
    }

    #[test]
    fn recurring_task_outcome_keeps_active_and_releases_claim_and_binding() {
        use instrukt_runner::interfaces::{CronExpr, TaskTimingBasis};

        let (_dir, work, project, repo_dir, slug, plan) = approved_task_fixture(
            "hourly-check",
            Some(TaskSchedule::Cron(CronExpr::parse("0 * * * *").unwrap())),
        );
        let occ1 = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        complete_task_occurrence(
            &work,
            &project,
            &repo_dir,
            &slug,
            plan,
            TaskTimingBasis::Cron,
            occ1,
        );
        let addr = TodoAddress {
            slug,
            identity: None,
        };
        let after1 = work.show(&project, &addr).unwrap().record;
        assert_eq!(after1.status, TodoStatus::Active);
        assert!(after1.claim.is_none());
        assert!(
            after1
                .bindings
                .iter()
                .all(|b| b.attempt.released_at.is_some())
        );
    }

    #[test]
    fn recurring_task_refuses_stale_firing_start_for_completed_occurrence() {
        use instrukt_runner::interfaces::{CronExpr, TaskTimingBasis};

        let (_dir, work, project, repo_dir, slug, plan) = approved_task_fixture(
            "hourly-check",
            Some(TaskSchedule::Cron(CronExpr::parse("0 * * * *").unwrap())),
        );
        let occ1 = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        complete_task_occurrence(
            &work,
            &project,
            &repo_dir,
            &slug,
            plan,
            TaskTimingBasis::Cron,
            occ1,
        );
        assert!(
            work.stamp(
                &project,
                &slug,
                &StampRequest::TaskFiringStarted {
                    occurrence: Some(occ1),
                },
                &repo_dir,
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn recurring_task_admits_next_occurrence_after_prior_outcome() {
        use instrukt_runner::interfaces::{
            CronExpr, SessionBindings, TaskFirings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (_dir, work, project, repo_dir, slug, plan) = approved_task_fixture(
            "hourly-check",
            Some(TaskSchedule::Cron(CronExpr::parse("0 * * * *").unwrap())),
        );
        let occ1 = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        let occ2 = jiff::Timestamp::from_second(1_800_003_600).unwrap();
        let (writer, res1) = complete_task_occurrence(
            &work,
            &project,
            &repo_dir,
            &slug,
            plan.clone(),
            TaskTimingBasis::Cron,
            occ1,
        );
        let res2 = work
            .reserve_task_run(
                &project,
                &slug,
                &TaskRunReservationRequest {
                    occurrence: occ2,
                    writer: writer.clone(),
                    role: RoleName::parse("task-preparer").unwrap(),
                    plan,
                    timing_basis: TaskTimingBasis::Cron,
                },
            )
            .unwrap();
        assert_ne!(res1.key, res2.key);
        work.record_firing_started(&project, &slug, occ2, &writer)
            .unwrap();
    }

    #[test]
    fn open_work_sessions_protects_direct_task_plan_writer_without_binding() {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::OpenWorkSessions;

        struct DirectWriterCaller;
        impl instrukt_core::interfaces::CallerIdentityLookup for DirectWriterCaller {
            fn lookup_caller(
                &self,
                _env: &instrukt_core::config::Env,
            ) -> Option<instrukt_core::interfaces::CallerIdentity> {
                Some(instrukt_core::interfaces::CallerIdentity {
                    session: SessionRef::parse("t3:direct-writer-1").unwrap(),
                    agent: None,
                })
            }
            fn caller_variables(&self) -> &'static [&'static str] {
                &["T3CODE_THREAD_ID"]
            }
        }

        let (dir, work, project, repo_dir) = work_fixture("    enabled: true\n");
        let slug = TodoSlug::parse("direct-plan").unwrap();
        work.create(
            &project,
            CreateRequest {
                slug: slug.clone(),
                content: "Task intent\n".into(),
                kind: TodoKind::Task,
                icebox: false,
                after: vec![],
                group: None,
                schedule: None,
                catch_up: None,
                human_involved: None,
                hold: None,
            },
        )
        .unwrap();
        let writer = SessionRef::parse("t3:direct-writer-1").unwrap();
        let writer_work = Work::new(
            instrukt_core::home::Home::at_user_home(dir.path().join("home")),
            instrukt_core::config::Env::from_pairs([
                ("T3CODE_THREAD_ID", "direct-writer-1"),
                ("GIT_AUTHOR_NAME", "Dev"),
            ])
            .with_caller(&DirectWriterCaller),
            std::sync::Arc::new(|| jiff::Timestamp::from_second(1_800_000_000).unwrap()),
            instrukt_runtime::RuntimeRegistry::default(),
        );
        writer_work
            .write_artifact(&project, &slug, artifact_names::TASK_PLAN, "Plan v1\n")
            .unwrap();
        work.stamp(
            &project,
            &slug,
            &StampRequest::Approval {
                gate: crate::evidence::ApprovalGate::Task,
                reasoning: None,
            },
            &repo_dir,
            None,
        )
        .unwrap();

        let rec = work
            .show(
                &project,
                &TodoAddress {
                    slug,
                    identity: None,
                },
            )
            .unwrap()
            .record;
        assert_ne!(
            rec.created_by,
            crate::evidence::Actor::Session(writer.clone()),
            "test must distinguish task-plan writer from todo creator"
        );
        assert!(rec.bindings.is_empty(), "test must have no session binding");
        assert!(rec.claim.is_none(), "test must have no active claim");

        let protected = work.open_work_sessions(&project).unwrap();
        assert!(
            protected.contains(&writer),
            "direct task-plan writer without a session_bindings row must be protected: {protected:?}"
        );
    }

    #[test]
    fn diagnosis_unresolved_sets_automatic_condition_hold() {
        let (_dir, work, project, repo_dir) = work_fixture(
            "    enabled: true\n    prep: {enabled: true}\n    work: {enabled: true}\n",
        );
        let slug = TodoSlug::parse("bug-unresolved").unwrap();
        let created = work
            .create(
                &project,
                CreateRequest {
                    slug: slug.clone(),
                    content: "Bug intent.".into(),
                    kind: TodoKind::Bug,
                    icebox: false,
                    after: Vec::new(),
                    group: None,
                    schedule: None,
                    catch_up: None,
                    human_involved: None,
                    hold: None,
                },
            )
            .unwrap()
            .value;
        work.write_artifact(&project, &slug, artifact_names::DIAGNOSIS, "Still open.")
            .unwrap();
        work.stamp(
            &project,
            &slug,
            &StampRequest::DiagnosisUnresolved {
                reason: "waiting on external repro".into(),
            },
            &repo_dir,
            None,
        )
        .unwrap();
        let shown = work.show(&project, &TodoAddress::exact(&created)).unwrap();
        let hold = shown
            .record
            .hold
            .expect("unresolved diagnosis places a hold");
        assert_eq!(hold.source, HoldSource::Automatic);
        assert!(!hold.needs_human);
        assert_eq!(hold.needs_human_by, hold.by);
        assert_eq!(hold.needs_human_at, hold.at);
    }

    fn held_todo_with_coordinator(
        hold: Option<ManualHold>,
    ) -> (
        tempfile::TempDir,
        Work,
        ProjectRef,
        TodoSlug,
        TodoRecord,
        jiff::Timestamp,
    ) {
        struct CoordCaller;
        impl instrukt_core::interfaces::CallerIdentityLookup for CoordCaller {
            fn lookup_caller(
                &self,
                _env: &instrukt_core::config::Env,
            ) -> Option<instrukt_core::interfaces::CallerIdentity> {
                Some(instrukt_core::interfaces::CallerIdentity {
                    session: instrukt_core::ids::SessionRef::parse("t3:coord-2").unwrap(),
                    agent: None,
                })
            }
            fn caller_variables(&self) -> &'static [&'static str] {
                &["T3CODE_THREAD_ID"]
            }
        }
        let (dir, work_a, project, _repo_dir) = work_fixture(
            "    enabled: true\n    prep: {enabled: true}\n    work: {enabled: true}\n",
        );
        let slug = TodoSlug::parse("hold-flip").unwrap();
        let created = work_a
            .create(
                &project,
                CreateRequest {
                    slug: slug.clone(),
                    content: "Wait on upstream release.".into(),
                    kind: TodoKind::Change,
                    icebox: false,
                    after: Vec::new(),
                    group: None,
                    schedule: None,
                    catch_up: None,
                    human_involved: None,
                    hold,
                },
            )
            .unwrap()
            .value;
        let env_coord = instrukt_core::config::Env::from_pairs([
            ("T3CODE_THREAD_ID", "coord-2"),
            ("GIT_AUTHOR_NAME", "Coordinator"),
        ])
        .with_caller(&CoordCaller);
        let later = jiff::Timestamp::from_second(1_800_000_500).unwrap();
        let work_coord = Work::new(
            work_a.home().clone(),
            env_coord,
            std::sync::Arc::new(move || later),
            instrukt_runtime::RuntimeRegistry::default(),
        );
        (dir, work_coord, project, slug, created, later)
    }

    #[test]
    fn updating_hold_needs_human_to_its_current_value_is_a_no_op() {
        let (_dir, work_coord, project, slug, created, _later) =
            held_todo_with_coordinator(Some(ManualHold {
                reason: "waiting for upstream crate".into(),
                needs_human: true,
            }));
        let original_hold = created.hold.expect("created on hold");
        let noop = work_coord
            .update(
                &project,
                &slug,
                UpdateRequest {
                    hold_needs_human: Some(true),
                    ..Default::default()
                },
                None,
            )
            .unwrap()
            .value
            .record;
        assert_eq!(noop.revision, created.revision);
        assert_eq!(noop.hold.as_ref(), Some(&original_hold));
    }

    #[test]
    fn updating_hold_needs_human_in_place_updates_provenance_without_re_placing_the_hold() {
        let (_dir, work_coord, project, slug, created, later) =
            held_todo_with_coordinator(Some(ManualHold {
                reason: "waiting for upstream crate".into(),
                needs_human: true,
            }));
        let original_hold = created.hold.expect("created on hold");
        let flipped = work_coord
            .update(
                &project,
                &slug,
                UpdateRequest {
                    hold_needs_human: Some(false),
                    ..Default::default()
                },
                None,
            )
            .unwrap()
            .value
            .record;
        assert_eq!(flipped.revision, created.revision + 1);
        assert!(flipped.hold_history.is_empty());
        let hold = flipped.hold.expect("still held");
        assert_eq!(hold.source, original_hold.source);
        assert_eq!(hold.reason, original_hold.reason);
        assert_eq!(hold.by, original_hold.by);
        assert_eq!(hold.at, original_hold.at);
        assert!(!hold.needs_human);
        assert_ne!(hold.needs_human_by, original_hold.by);
        assert_eq!(hold.needs_human_at, later);
    }

    #[test]
    fn updating_hold_needs_human_alongside_release_is_refused() {
        let (_dir, work_coord, project, slug, _created, _later) =
            held_todo_with_coordinator(Some(ManualHold {
                reason: "waiting for upstream crate".into(),
                needs_human: true,
            }));
        assert!(
            work_coord
                .update(
                    &project,
                    &slug,
                    UpdateRequest {
                        release: true,
                        hold_needs_human: Some(true),
                        ..Default::default()
                    },
                    None,
                )
                .is_err()
        );
    }

    #[test]
    fn updating_hold_needs_human_alongside_hold_is_refused() {
        let (_dir, work_coord, project, slug, _created, _later) =
            held_todo_with_coordinator(Some(ManualHold {
                reason: "waiting for upstream crate".into(),
                needs_human: true,
            }));
        assert!(
            work_coord
                .update(
                    &project,
                    &slug,
                    UpdateRequest {
                        hold: Some(ManualHold {
                            reason: "another".into(),
                            needs_human: true,
                        }),
                        hold_needs_human: Some(false),
                        ..Default::default()
                    },
                    None,
                )
                .is_err()
        );
    }

    #[test]
    fn updating_hold_needs_human_on_an_unheld_todo_is_refused() {
        let (_dir, work_coord, project, slug, _created, _later) = held_todo_with_coordinator(None);
        assert!(
            work_coord
                .update(
                    &project,
                    &slug,
                    UpdateRequest {
                        hold_needs_human: Some(false),
                        ..Default::default()
                    },
                    None,
                )
                .is_err()
        );
    }

    #[test]
    fn unresolved_prior_executor_binding_blocks_task_reservation_and_start() {
        use instrukt_core::ids::SessionRef;
        use instrukt_runner::interfaces::{
            CronExpr, SessionBindings, TaskFirings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (dir, work, project, _repo_dir, slug, plan) = approved_task_fixture(
            "hourly-prior-open",
            Some(TaskSchedule::Cron(CronExpr::parse("0 * * * *").unwrap())),
        );
        let writer = SessionRef::parse("t3:orch-1").unwrap();
        let occ1: jiff::Timestamp = "2030-01-06T09:00:00Z".parse().unwrap();
        let occ2: jiff::Timestamp = "2030-01-06T10:00:00Z".parse().unwrap();
        let db = instrukt_core::state_db::rusqlite::Connection::open(
            dir.path().join("home/.instrukt/state/instrukt.db"),
        )
        .unwrap();
        let todo_id: String = db
            .query_row("SELECT id FROM todos WHERE slug=?1", [slug.as_str()], |r| {
                r.get(0)
            })
            .unwrap();
        let key1 = instrukt_runner::keyed::task_key(project.slug.as_str(), &todo_id, occ1);
        let legacy_evidence = serde_json::json!({
            "role": "task-runner",
            "session": "t3:legacy-exec-1",
            "worktree": null,
            "runtime": "t3",
            "native_placement": null,
            "assignment": "task",
            "occurrence": occ1.to_string(),
            "attempt": 1,
            "semantic_key": key1,
            "native_assignment": null,
            "lane": "task_run",
            "start_from": null,
            "no_start_reason": null,
            "branch": null,
            "base_head": null,
            "completion_sequence": null,
            "completed_head": null,
            "failure_reason": null,
            "failure_head": null,
            "failure_workspace": null,
            "failed_at": null,
            "released_at": null,
            "task_run": {"kind": "prior_executor"}
        })
        .to_string();
        db.execute(
            "INSERT INTO session_bindings (todo_id, role, attempt, semantic_key, runtime, session, evidence)
             VALUES (?1, 'task-runner', 1, ?2, 't3', 't3:legacy-exec-1', ?3)",
            [&todo_id, &key1, &legacy_evidence],
        )
        .unwrap();
        drop(db);

        assert!(
            work.reserve_task_run(
                &project,
                &slug,
                &TaskRunReservationRequest {
                    occurrence: occ2,
                    writer: writer.clone(),
                    role: RoleName::parse("task-preparer").unwrap(),
                    plan,
                    timing_basis: TaskTimingBasis::Cron,
                },
            )
            .is_err()
        );
        assert!(
            work.record_firing_started(&project, &slug, occ2, &writer)
                .is_err()
        );
    }

    #[test]
    fn delivered_todo_owner_reserves_and_completes_task_while_retaining_history() {
        use instrukt_core::ids::{CommitSha, SessionRef};
        use instrukt_core::state_db::StateRead;
        use instrukt_runner::interfaces::{
            SessionBindings, TaskFirings, TaskRunReservationRequest, TaskTimingBasis,
        };

        let (_dir, work, project, repo_dir) = work_fixture("    enabled: true\n");
        let owner = SessionRef::parse("t3:orch-1").unwrap();
        let prereq = TodoSlug::parse("build-feature").unwrap();
        work.create(
            &project,
            CreateRequest {
                slug: prereq.clone(),
                content: "Feature work.\n".into(),
                kind: TodoKind::Change,
                icebox: false,
                after: vec![],
                group: None,
                schedule: None,
                catch_up: None,
                human_involved: None,
                hold: None,
            },
        )
        .unwrap();
        let prereq_id = work
            .show(
                &project,
                &TodoAddress {
                    slug: prereq.clone(),
                    identity: None,
                },
            )
            .unwrap()
            .record
            .id;
        // Record a Driver binding for `owner` on `build-feature` and deliver it
        // without releasing `released_at` to cover both released and unreleased
        // delivered bindings.
        let prereq_key = format!("instrukt:todo:demo/{prereq_id}:todo-owner:1");
        let driver_evidence = serde_json::json!({
            "role": "todo-owner",
            "session": owner.to_string(),
            "worktree": null,
            "runtime": "t3",
            "native_placement": null,
            "assignment": "driver",
            "occurrence": null,
            "attempt": 1,
            "semantic_key": prereq_key,
            "native_assignment": null,
            "lane": "work",
            "start_from": null,
            "no_start_reason": null,
            "branch": null,
            "base_head": null,
            "completion_sequence": null,
            "completed_head": null,
            "failure_reason": null,
            "failure_head": null,
            "failure_workspace": null,
            "failed_at": null,
            "released_at": null
        })
        .to_string();
        let db = instrukt_core::state_db::rusqlite::Connection::open(work.home().state_db_file())
            .unwrap();
        db.execute(
            "INSERT INTO session_bindings (todo_id, role, attempt, semantic_key, runtime, session, evidence)
             VALUES (?1, 'todo-owner', 1, ?2, 't3', ?3, ?4)",
            [
                prereq_id.as_str(),
                prereq_key.as_str(),
                &owner.to_string(),
                &driver_evidence,
            ],
        )
        .unwrap();
        drop(db);

        // Create a one-off task gated on `build-feature` whose plan is written
        // directly by `owner`, then deliver `build-feature`.
        let task_slug = TodoSlug::parse("nightly-round").unwrap();
        work.create(
            &project,
            CreateRequest {
                slug: task_slug.clone(),
                content: "Run maintenance.\n".into(),
                kind: TodoKind::Task,
                icebox: false,
                after: vec![prereq.clone()],
                group: None,
                schedule: None,
                catch_up: None,
                human_involved: None,
                hold: None,
            },
        )
        .unwrap();
        work.write_artifact(&project, &task_slug, artifact_names::TASK_PLAN, "Plan v1\n")
            .unwrap();
        work.stamp(
            &project,
            &task_slug,
            &StampRequest::Approval {
                gate: crate::evidence::ApprovalGate::Task,
                reasoning: None,
            },
            &repo_dir,
            None,
        )
        .unwrap();

        let head = String::from_utf8(
            std::process::Command::new("git")
                .args(["-C", repo_dir.to_str().unwrap(), "rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        work.deliver(&project, &prereq, &CommitSha::parse(head.trim()).unwrap())
            .unwrap();
        let task_record = work
            .show(
                &project,
                &TodoAddress {
                    slug: task_slug.clone(),
                    identity: None,
                },
            )
            .unwrap()
            .record;
        let plan = crate::workflow::authorized_task_plan(&crate::work::_ports::to_evidence(
            task_record.clone(),
            vec![],
        ))
        .expect("authorized plan");

        let occ = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        let reserved = work
            .reserve_task_run(
                &project,
                &task_slug,
                &TaskRunReservationRequest {
                    occurrence: occ,
                    writer: owner.clone(),
                    role: RoleName::parse("task-preparer").unwrap(),
                    plan,
                    timing_basis: TaskTimingBasis::Unscheduled,
                },
            )
            .unwrap();
        assert_eq!(reserved.todo_id, task_record.id);

        // Active task binding wins in recorded_assignment and session_owner,
        // while assignment_candidates still retains the delivered todo for worked_on.
        let read = StateRead::open(work.home()).unwrap().unwrap();
        let active_assignment = crate::work::recorded_assignment(&read, &owner, &[])
            .unwrap()
            .expect("resolved active task");
        assert_eq!(
            active_assignment.todo.as_deref(),
            Some(task_record.id.as_str())
        );
        assert_eq!(active_assignment.role.as_str(), "task-preparer");
        let all_candidates =
            crate::work::_assignment::assignment_candidates(read.conn(), read.path(), &owner, &[])
                .unwrap();
        assert!(all_candidates.iter().any(|c| c.is_on(prereq_id.as_str())));
        assert!(
            all_candidates
                .iter()
                .any(|c| c.is_on(task_record.id.as_str()))
        );
        drop(read);

        let session_owner = work
            .session_owner(&owner)
            .unwrap()
            .expect("live task session_owner");
        assert_eq!(session_owner.key, reserved.key);

        // Completing the one-off task delivers it too; recorded_assignment must
        // still resolve cleanly across the two delivered todos.
        work.record_firing_started(&project, &task_slug, occ, &owner)
            .unwrap();
        work.stamp(
            &project,
            &task_slug,
            &StampRequest::TaskOutcome {
                result: crate::evidence::TaskResult::Success,
                reason: None,
                occurrence: Some(occ),
            },
            &repo_dir,
            None,
        )
        .unwrap();
        let read = StateRead::open(work.home()).unwrap().unwrap();
        let after_delivery = crate::work::recorded_assignment(&read, &owner, &[])
            .unwrap()
            .expect("resolved after both delivered");
        assert_eq!(
            after_delivery.todo.as_deref(),
            Some(task_record.id.as_str()),
            "most recent delivered todo must win over earlier delivered todo"
        );
    }
}
