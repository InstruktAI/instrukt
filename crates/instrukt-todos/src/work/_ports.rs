//! Work's implementations of the interfaces other contexts declare: the
//! runner's work interfaces, workflow's evidence read and core's todo
//! existence.

use std::collections::BTreeMap;

use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::interfaces::{
    InterfaceError, TodoExistence, TodoTargetRecord, TodoTargetWorkspace,
};
use instrukt_runner::interfaces::{
    ActiveSessionBinding, ActiveTaskBinding, ActiveTodoSummary, AssignmentKind, AutomaticHolds,
    ClaimOutcome, Claimant, Claims, ConfirmedMentionHandover, FleetRecord, HoldCause,
    MentionStandingMap, OpenWorkSessions, Pickup, PickupCandidate, ProjectRef, Reflection,
    ReflectionPass, ReflectionReport, RefreshedMention, RetentionPurge, RoleSession,
    SessionBinding, SessionBindings, SessionOwner, TaskFirings, TaskOccurrenceStanding,
    TaskPreparerStatus, TodoKind, WorkInterfaceError,
};
use instrukt_runner::standing::BindingHome;
use jiff::Timestamp;

use super::_envelope::ShownStatus;
use super::_error::WorkError;
use super::_model::{Binding, Claim, TodoId, TodoRecord};
use super::_reflection_session::ReflectionSession;
use super::_remote::RemoteOperation;
use super::_session::{self, Session};
use super::_store;
use super::Work;
use crate::evidence::{
    Actor, ArtifactHistory, ArtifactVersion, ClaimRecord, HoldRecord, HoldSource, Prerequisite,
    RoleBinding, TodoEvidence, TodoStatus, WorkEvidence,
};

/// The actor automatic holds and runner claims are attributed to: the
/// runner acts outside any agent session.
const RUNNER: &str = "instrukt runner";

impl Pickup for Work {
    fn pickup_candidates(
        &self,
        project: &ProjectRef,
        kinds: &[TodoKind],
    ) -> Result<Vec<PickupCandidate>, WorkInterfaceError> {
        if !self.hands_out(&project.slug)? {
            return Ok(Vec::new());
        }
        let s = Session::open_read(self, project)?;
        let machine = s.machine()?;
        // The runner's own claims on this computer that no session took up
        // yet are offered again, and dispatched rather than stranded.
        let pending_here: Vec<TodoId> = s
            .items
            .iter()
            .filter(|it| {
                it.record
                    .claim
                    .as_ref()
                    .is_some_and(|c| c.machine == machine && c.session.is_none())
            })
            .map(|it| it.record.id.clone())
            .collect();
        let mut records: Vec<TodoRecord> = s.known_records();
        records.retain(|r| {
            r.status == TodoStatus::Active
                && r.hold.is_none()
                && (r.claim.is_none() || pending_here.contains(&r.id))
                && kinds.contains(&r.kind)
        });
        records.sort_by_key(|r| r.created);
        let mut ordered: Vec<TodoRecord> = Vec::with_capacity(records.len());
        while !records.is_empty() {
            let next = records
                .iter()
                .position(|r| {
                    r.after
                        .iter()
                        .all(|p| !records.iter().any(|other| other.id == p.id))
                })
                .unwrap_or(0);
            ordered.push(records.remove(next));
        }
        let selected_runtime = s
            .config
            .runner_runtime()
            .ok()
            .and_then(|rt| instrukt_core::ids::RuntimeName::parse(rt.name()).ok());
        Ok(ordered
            .into_iter()
            .map(|record| PickupCandidate {
                claimed_here: pending_here.contains(&record.id),
                timing: super::_tasks::timing(&record, selected_runtime.as_ref()),
                kind: record.kind,
                todo: record.slug,
            })
            .collect())
    }

    fn active_unheld_todos(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<ActiveTodoSummary>, WorkInterfaceError> {
        // Read from the record alone: a computer that runs only others' todos
        // has nothing set up for todos of its own.
        let items = _store::Store::new(self.home(), &project.slug).items()?;
        let machine = instrukt_core::machine::machine_id(self.home()).map_err(WorkError::from)?;
        let mut out = Vec::new();
        for item in &items {
            let record = &item.record;
            if record.status != TodoStatus::Active || record.hold.is_some() {
                continue;
            }
            out.push(ActiveTodoSummary {
                id: record.id.as_str().to_owned(),
                slug: record.slug.clone(),
                claimed_session: record.claim.as_ref().and_then(|c| c.session.clone()),
                claimed_here: record.claim.as_ref().is_some_and(|c| c.machine == machine),
            });
        }
        Ok(out)
    }
}

impl Claims for Work {
    fn record_claim(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        claimant: &Claimant,
    ) -> Result<ClaimOutcome, WorkInterfaceError> {
        if let Some(home) = self.elsewhere(project, todo)? {
            return Ok(home.claim()?);
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let machine = s.machine()?;
        let session = match claimant {
            Claimant::Runner => None,
            Claimant::Session(session) => Some(session.clone()),
        };
        let record = &s.items[index].record;
        if let Some(caller) = &session
            && record.kind == TodoKind::Task
            && crate::workflow::task_approval_satisfied(&to_evidence(record.clone(), Vec::new()))
        {
            super::_tasks::require_task_preparer(record, None, caller)?;
        }
        if let Some(claim) = &record.claim {
            if claim.machine != machine {
                return Ok(ClaimOutcome::ClaimedElsewhere);
            }
            let holds = match &session {
                None => claim.session.is_none(),
                Some(session) => {
                    claim.session.as_ref() == Some(session)
                        || record.bindings.iter().any(|b| {
                            b.session.as_ref() == Some(session) && b.attempt.released_at.is_none()
                        })
                }
            };
            if !holds {
                return Ok(ClaimOutcome::ClaimedElsewhere);
            }
            // This computer's unassigned claim passes to the todo's live
            // driver session taking it up
            // (`project/instrukt/spec/feature/work/dependencies-and-holds`),
            // as `record_dispatch` assigns it to a started session.
            if let Some(session) = &session
                && claim.session.is_none()
                && record.bindings.iter().any(|binding| {
                    binding.session.as_ref() == Some(session)
                        && binding.attempt.assignment == AssignmentKind::Driver
                        && binding.attempt.released_at.is_none()
                })
            {
                s.commit("claim taken up by its orchestrator", |s| {
                    let claim = s.items[index].record.claim.as_mut().ok_or_else(|| {
                        WorkError::refused("the execution claim was released during pickup")
                    })?;
                    claim.session = Some(session.clone());
                    Ok(())
                })?;
                return Ok(ClaimOutcome::Claimed);
            }
            return Ok(ClaimOutcome::AlreadyHeld);
        }
        if record.status != TodoStatus::Active {
            return Err(WorkError::refused(format!(
                "only active work is claimed; `{todo}` is not active"
            ))
            .into());
        }
        if session.is_none() && record.hold.is_some() {
            return Err(WorkError::refused(format!(
                "`{todo}` is on hold; automatic dispatch does not claim it"
            ))
            .into());
        }
        let now = s.now;
        s.commit("claimed", |s| {
            s.items[index].record.claim = Some(Claim {
                machine,
                session,
                at: now,
            });
            Ok(())
        })?;
        Ok(ClaimOutcome::Claimed)
    }

    fn release_claim(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        claimant: &Claimant,
    ) -> Result<(), WorkInterfaceError> {
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let machine = s.machine()?;
        let record = &s.items[index].record;
        let Some(claim) = &record.claim else {
            return Ok(());
        };
        // The holders `work-dispatch` names: on the claiming computer, the
        // runner for its own claim, or the session that claimed or is bound
        // to the todo (as `todo update --unclaim`).
        let holds = claim.machine == machine
            && match claimant {
                Claimant::Runner => claim.session.is_none(),
                Claimant::Session(session) => {
                    claim.session.as_ref() == Some(session)
                        || record.bindings.iter().any(|b| {
                            b.session.as_ref() == Some(session) && b.attempt.released_at.is_none()
                        })
                }
            };
        if !holds {
            return Err(WorkError::refused(format!(
                "`{todo}` is claimed elsewhere; only its holder releases the claim"
            ))
            .into());
        }
        s.commit("released", |s| {
            s.items[index].record.claim = None;
            Ok(())
        })?;
        Ok(())
    }
}

fn checked_replacement(
    record: &super::_model::TodoRecord,
    machine: &instrukt_core::machine::MachineId,
    key: &str,
    stopped: &SessionRef,
) -> Result<usize, WorkError> {
    let index = record
        .bindings
        .iter()
        .position(|binding| binding.attempt.semantic_key == key)
        .ok_or_else(|| {
            WorkError::refused("the replacement key no longer identifies this assignment")
        })?;
    let old = &record.bindings[index];
    if old.attempt.assignment == AssignmentKind::Task
        || old
            .attempt
            .semantic_key
            .starts_with(instrukt_runner::keyed::TASK_KEY_PREFIX)
    {
        return Err(WorkError::refused(
            "task executions stay with their preparing session and cannot be replaced",
        ));
    }
    let claim = record
        .claim
        .as_ref()
        .ok_or_else(|| WorkError::refused("the replacement has no current execution claim"))?;
    if old
        .session
        .as_ref()
        .is_some_and(|session| session != stopped)
        || old.attempt.released_at.is_some()
        || &claim.machine != machine
        || claim
            .session
            .as_ref()
            .is_some_and(|session| Some(session) != old.session.as_ref())
    {
        return Err(WorkError::refused(
            "the replacement does not match the current todo binding and claim",
        ));
    }
    if let Some(path) = old.worktree.as_ref() {
        if let Some(expected) = old.attempt.branch.as_ref() {
            let branch = instrukt_core::git::run(path, ["branch", "--show-current"])
                .map_err(|e| WorkError::refused(e.to_string()))?;
            if branch.trim() != expected {
                return Err(WorkError::refused(
                    "retained phase worktree no longer carries its captured branch",
                ));
            }
        }
        if let Some(base) = old.attempt.base_head.as_ref().map(|base| base.as_str()) {
            instrukt_core::git::run(path, ["merge-base", "--is-ancestor", base, "HEAD"]).map_err(
                |e| {
                    WorkError::refused(format!(
                        "retained phase worktree differs from its captured base: {e}"
                    ))
                },
            )?;
        }
    }
    Ok(index)
}

/// Whether item `index`, as the state database holds it now, admits a native
/// start or follow-up on this computer: still active, unheld and claimed by
/// `machine` with no session, and holding the assignment `holds` accepts,
/// whatever its reflection. The session's own copy is never the evidence:
/// another command can have replaced the row since the commit. Why it does
/// not, otherwise.
pub(super) fn admitted(
    s: &Session<'_>,
    index: usize,
    machine: &instrukt_core::machine::MachineId,
    holds: impl Fn(&Binding) -> bool,
) -> Result<(), &'static str> {
    let Some(live) = s.confirmed(index).map_err(|_| "cannot be read back")? else {
        return Err("is gone from this computer's record");
    };
    let record = &live.record;
    if record.status != TodoStatus::Active
        || record.hold.is_some()
        || !record
            .claim
            .as_ref()
            .is_some_and(|c| &c.machine == machine && c.session.is_none())
    {
        return Err("no longer stands on this computer's unassigned execution claim");
    }
    if !record.bindings.iter().any(holds) {
        return Err("is no longer recorded");
    }
    Ok(())
}

fn replacement_todo(s: &Session<'_>, key: &str) -> Result<TodoSlug, WorkError> {
    let mut owners = s.items.iter().filter(|item| {
        item.record
            .bindings
            .iter()
            .any(|binding| binding.attempt.semantic_key == key)
    });
    let todo = owners
        .next()
        .map(|item| item.record.slug.clone())
        .ok_or_else(|| WorkError::refused("the replacement key has no local todo assignment"))?;
    if owners.next().is_some() {
        return Err(WorkError::refused(
            "the replacement key identifies multiple todo assignments",
        ));
    }
    Ok(todo)
}

/// The sessions the runner drives `record` with, none once it is delivered or
/// withdrawn.
fn record_role_sessions(record: &TodoRecord, project: &ProjectSlug) -> Vec<RoleSession> {
    if matches!(record.status, TodoStatus::Delivered | TodoStatus::Removed) {
        return Vec::new();
    }
    let drivers: BTreeMap<&RoleName, &SessionRef> = record
        .bindings
        .iter()
        .filter(|b| b.attempt.assignment == AssignmentKind::Driver && b.attempt.failed_at.is_none())
        // A later attempt of the role takes the place of an earlier one.
        .filter_map(|b| Some((&b.role, b.session.as_ref()?)))
        .collect();
    let mut found: Vec<(RoleName, SessionRef)> = drivers
        .into_iter()
        .map(|(role, session)| (role.clone(), session.clone()))
        .collect();
    if record.kind == TodoKind::Task
        && let TaskPreparerStatus::Resolved {
            session,
            role: Some(role),
        } = super::_tasks::resolve_task_preparer(record, None)
    {
        found.push((role, session));
    }
    found
        .into_iter()
        .map(|(role, session)| RoleSession {
            session,
            role,
            home: BindingHome::Project(project.clone()),
        })
        .collect()
}

impl SessionBindings for Work {
    fn release_unstarted(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        key: &str,
    ) -> Result<(), WorkInterfaceError> {
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let machine = s.machine()?;
        if !s.items[index]
            .record
            .claim
            .as_ref()
            .is_some_and(|claim| claim.machine == machine && claim.session.is_none())
        {
            return Err(WorkError::refused(
                "unstarted release needs this runner's unassigned claim",
            )
            .into());
        }
        let state = instrukt_core::state_db::StateRead::open(s.home())
            .map_err(WorkError::from)?
            .ok_or_else(|| WorkError::refused("missing reservation database"))?;
        let attempted: bool = state
            .conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_bindings WHERE semantic_key=?1)",
                [key],
                |row| row.get(0),
            )
            .map_err(instrukt_core::state_db::StateDbError::sqlite(state.path()))
            .map_err(WorkError::from)?;
        if attempted {
            return Err(WorkError::refused(
                "runtime start evidence exists; preserve this assignment for reconciliation",
            )
            .into());
        }
        let now = s.now;
        s.commit("selection exhausted before start", |s| {
            let binding = s.items[index]
                .record
                .bindings
                .iter_mut()
                .find(|binding| {
                    binding.attempt.semantic_key == key
                        && binding.session.is_none()
                        && binding.attempt.released_at.is_none()
                })
                .ok_or_else(|| WorkError::refused("no fresh unbound reservation"))?;
            binding.attempt.released_at = Some(now);
            binding.attempt.no_start_reason =
                Some("No eligible configured model; runtime creation was not attempted.".into());
            Ok(())
        })?;
        Ok(())
    }

    fn reserve_dispatch(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        role: &RoleName,
        lane: &instrukt_runner::interfaces::Lane,
    ) -> Result<instrukt_runner::interfaces::DispatchReservation, WorkInterfaceError> {
        use instrukt_runner::interfaces::{AssignmentKind, DispatchReservation};
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let machine = s.machine()?;
        // A placed todo's checkout is on its computer: no path or branch
        // here says anything about it.
        let placed = self.placement(project, todo)?.is_some();
        let record = &s.items[index].record;
        if record.status != TodoStatus::Active
            || record.hold.is_some()
            || !record
                .claim
                .as_ref()
                .is_some_and(|c| c.machine == machine && c.session.is_none())
        {
            return Err(WorkError::refused(
                "dispatch needs this computer's reflected, unassigned execution claim",
            )
            .into());
        }
        if let Some(retained) = record
            .bindings
            .iter()
            .rev()
            .find(|b| {
                &b.role == role
                    && b.attempt.assignment == AssignmentKind::Driver
                    && b.attempt.lane == Some(*lane)
                    && b.session.is_some()
                    && b.worktree
                        .as_ref()
                        .is_some_and(|tree| placed || tree.is_dir())
                    && b.attempt.failed_at.is_none()
            })
            .cloned()
        {
            let selected_runtime = instrukt_core::ids::RuntimeName::parse(
                s.config.runner_runtime().map_err(WorkError::from)?.name(),
            )
            .map_err(|e| WorkError::refused(e.to_string()))?;
            if retained.attempt.runtime.as_ref() != Some(&selected_runtime) {
                return Err(WorkError::refused("retained phase belongs to another runtime").into());
            }
            if retained.attempt.released_at.is_some() {
                s.commit("resume retained driver", |s| {
                    let binding = s.items[index]
                        .record
                        .bindings
                        .iter_mut()
                        .find(|b| b.attempt.semantic_key == retained.attempt.semantic_key)
                        .ok_or_else(|| WorkError::refused("retained phase disappeared"))?;
                    binding.attempt.released_at = None;
                    Ok(())
                })?;
                let key = &retained.attempt.semantic_key;
                admitted(&s, index, &machine, |b| {
                    &b.attempt.semantic_key == key
                        && b.attempt.released_at.is_none()
                        && b.session == retained.session
                })
                .map_err(|why| {
                    WorkError::refused(format!(
                        "the resumed assignment {why}; no runtime follow-up was attempted"
                    ))
                })?;
            }
            return Ok(DispatchReservation::Existing(SessionBinding {
                title: retained
                    .attempt
                    .native_placement
                    .as_ref()
                    .map(|p| p.title.clone()),
                key: retained.attempt.semantic_key,
                session: retained
                    .session
                    .ok_or_else(|| WorkError::refused("retained phase has no native session"))?,
                worktree: retained.worktree,
            }));
        }
        let placement = (|| -> Result<_, WorkError> {
            if *lane == instrukt_runner::interfaces::Lane::TaskRun || record.kind == TodoKind::Task
            {
                return Ok(None);
            }
            let branch = format!("{}/work", record.slug);
            if let Some(pending) = record
                .bindings
                .iter()
                .rev()
                .find(|b| b.role == *role && b.attempt.released_at.is_none())
            {
                return Ok(Some(instrukt_runner::runtime::WorktreeRequest {
                    branch: pending
                        .attempt
                        .branch
                        .clone()
                        .ok_or_else(|| WorkError::refused("retained todo branch is missing"))?,
                    from: pending
                        .attempt
                        .start_from
                        .clone()
                        .ok_or_else(|| WorkError::refused("retained start base is missing"))?,
                    base: pending
                        .attempt
                        .base_head
                        .as_ref()
                        .ok_or_else(|| WorkError::refused("retained starting head is missing"))?
                        .to_string(),
                }));
            }
            if !placed
                && instrukt_core::git::succeeds(
                    &project.root,
                    [
                        "show-ref",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{branch}"),
                    ],
                )?
            {
                return Err(WorkError::refused(format!(
                    "todo branch `{branch}` already exists; no replacement worktree is created"
                )));
            }
            let (from, base) = super::_attempts::phase_base_for_todo(
                self,
                &project.slug,
                &record.id,
                &project.root,
                &branch,
            )?;
            Ok(Some(instrukt_runner::runtime::WorktreeRequest {
                branch,
                base: base.to_string(),
                from,
            }))
        })()?;
        let selected_runtime = instrukt_core::ids::RuntimeName::parse(
            s.config.runner_runtime().map_err(WorkError::from)?.name(),
        )
        .map_err(|e| WorkError::refused(e.to_string()))?;
        if record.bindings.iter().any(|b| {
            &b.role == role
                && b.attempt.released_at.is_none()
                && b.attempt
                    .runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime != &selected_runtime)
        }) {
            return Err(WorkError::refused("retained dispatch belongs to another runtime; reconcile that assignment before retrying").into());
        }
        if let Some(pending) = record
            .bindings
            .iter()
            .find(|b| b.attempt.released_at.is_none() && b.session.is_none())
        {
            if &pending.role != role || pending.attempt.occurrence.is_some() {
                return Err(WorkError::refused(format!(
                    "unresolved assignment `{}` must be reconciled first",
                    pending.attempt.semantic_key
                ))
                .into());
            }
            return Ok(DispatchReservation::Start {
                key: pending.attempt.semantic_key.clone(),
                worktree: placement,
            });
        }
        if let Some(active) = record
            .bindings
            .iter()
            .rev()
            .find(|b| &b.role == role && b.attempt.released_at.is_none())
            && let Some(session) = &active.session
        {
            return Ok(DispatchReservation::Existing(SessionBinding {
                title: active
                    .attempt
                    .native_placement
                    .as_ref()
                    .map(|p| p.title.clone()),
                key: active.attempt.semantic_key.clone(),
                session: session.clone(),
                worktree: active.worktree.clone(),
            }));
        }
        let number = record
            .bindings
            .iter()
            .filter(|b| &b.role == role)
            .map(|b| b.attempt.number)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| WorkError::refused("role attempt counter is exhausted"))?;
        let key = instrukt_runner::keyed::todo_key(
            project.slug.as_str(),
            record.id.as_str(),
            role.as_str(),
            number,
        );
        let binding = Binding {
            role: role.clone(),
            session: None,
            worktree: None,
            attempt: super::_model::Attempt {
                number,
                semantic_key: key.clone(),
                occurrence: None,
                runtime: Some(selected_runtime),
                lane: Some(*lane),
                branch: placement.as_ref().map(|p| p.branch.clone()),
                base_head: placement
                    .as_ref()
                    .map(|p| {
                        instrukt_core::ids::CommitSha::parse(&p.base)
                            .map_err(|e| WorkError::refused(e.to_string()))
                    })
                    .transpose()?,
                start_from: placement.as_ref().map(|p| p.from.clone()),
                assignment: AssignmentKind::Driver,
                ..Default::default()
            },
        };
        s.commit("dispatch reserved", |s| {
            s.items[index].record.bindings.push(binding);
            Ok(())
        })?;
        admitted(&s, index, &machine, |b| {
            b.attempt.semantic_key == key && b.attempt.released_at.is_none() && b.session.is_none()
        })
        .map_err(|why| {
            WorkError::refused(format!(
                "the dispatch reservation {why}; no runtime start was attempted"
            ))
        })?;
        Ok(DispatchReservation::Start {
            key,
            worktree: placement,
        })
    }

    fn session_binding(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        role: &RoleName,
    ) -> Result<Option<SessionBinding>, WorkInterfaceError> {
        let evidence =
            self.evidence(project, todo)?
                .ok_or_else(|| WorkInterfaceError::UnknownTodo {
                    project: project.slug.clone(),
                    todo: todo.clone(),
                })?;
        Ok(evidence
            .bindings
            .into_iter()
            .rev()
            .filter(|b| &b.role == role)
            .find_map(|b| {
                Some(SessionBinding {
                    title: b.attempt.native_placement.map(|p| p.title),
                    key: b.attempt.semantic_key,
                    session: b.session?,
                    worktree: b.worktree,
                })
            }))
    }

    fn session_owner(
        &self,
        session: &SessionRef,
    ) -> Result<Option<SessionOwner>, WorkInterfaceError> {
        use instrukt_core::state_db::rusqlite::OptionalExtension as _;
        let store = |error: String| WorkInterfaceError::Store { message: error };
        let Some(db) = instrukt_core::state_db::StateRead::open(&self.home)
            .map_err(|error| store(error.to_string()))?
        else {
            return Ok(None);
        };
        let row = db
            .conn()
            .query_row(
                "SELECT b.semantic_key,t.project,b.worktree FROM session_bindings b JOIN todos t ON t.id=b.todo_id WHERE b.session=?1 AND b.released_at IS NULL AND t.status NOT IN ('delivered', 'removed') ORDER BY b.rowid DESC LIMIT 1",
                [session.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| store(error.to_string()))?;
        let row = match row {
            Some(found) => Some(found),
            None => db
                .conn()
                .query_row(
                    "SELECT b.semantic_key,t.project,b.worktree
                     FROM session_bindings b
                     JOIN todos t ON t.id = b.todo_id
                     WHERE b.session = ?1
                       AND b.released_at IS NOT NULL
                       AND t.status NOT IN ('delivered', 'removed')
                     ORDER BY b.released_at DESC, b.rowid DESC
                     LIMIT 1",
                    [session.to_string()],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(|error| store(error.to_string()))?,
        };
        row.map(|(key, project, worktree)| {
            Ok(SessionOwner {
                key,
                project: ProjectSlug::parse(&project).map_err(|error| store(error.to_string()))?,
                worktree: worktree.map(Into::into),
            })
        })
        .transpose()
    }

    fn role_sessions(&self) -> Result<Vec<RoleSession>, WorkInterfaceError> {
        let mut sessions = Vec::new();
        for project in _store::open_projects(&self.home)? {
            for item in _store::read_items(&self.home, &project)? {
                sessions.extend(record_role_sessions(&item.record, &project));
            }
        }
        Ok(sessions)
    }

    fn check_dispatch_replacement(
        &self,
        project: &ProjectRef,
        key: &str,
        stopped: &SessionRef,
    ) -> Result<(), WorkInterfaceError> {
        let mut s = Session::open_read(self, project)?;
        let machine = s.machine()?;
        let todo = replacement_todo(&s, key)?;
        let index = s.enter(&todo)?;
        checked_replacement(&s.items[index].record, &machine, key, stopped)?;
        Ok(())
    }

    fn replace_dispatch(
        &self,
        project: &ProjectRef,
        binding: &SessionBinding,
        stopped: &SessionRef,
        accept_runtime: &mut dyn FnMut(
            &instrukt_core::state_db::rusqlite::Transaction<'_>,
        ) -> Result<(), instrukt_runner::state::StateError>,
    ) -> Result<(), WorkInterfaceError> {
        let mut s = Session::open(self, project)?;
        let machine = s.machine()?;
        let todo = replacement_todo(&s, &binding.key)?;
        let index = s.enter(&todo)?;
        let record = &s.items[index].record;
        let old_index = checked_replacement(record, &machine, &binding.key, stopped)?;
        let todo_id = record.id.clone();
        let role = record.bindings[old_index].role.clone();
        s.commit_with(
            "dispatch replaced",
            |s| {
                let record = &mut s.items[index].record;
                let old_index = checked_replacement(record, &machine, &binding.key, stopped)?;
                if stopped.runtime != binding.session.runtime {
                    return Err(WorkError::refused(
                        "the replacement is in a different runtime",
                    ));
                }
                let old = &mut record.bindings[old_index];
                let claim = record.claim.as_mut().ok_or_else(|| {
                    WorkError::refused("the replacement has no current execution claim")
                })?;
                old.session = Some(binding.session.clone());
                old.worktree.clone_from(&binding.worktree);
                claim.session = Some(binding.session.clone());
                Ok(())
            },
            |tx| {
                instrukt_runner::executions::replace_session(
                    tx,
                    &project.slug,
                    todo_id.as_str(),
                    &role,
                    stopped,
                    &binding.session,
                )
                .map_err(|error| WorkError::refused(error.to_string()))?;
                accept_runtime(tx).map_err(|error| WorkError::refused(error.to_string()))
            },
        )?;
        Ok(())
    }

    fn record_dispatch(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        dispatch: &instrukt_runner::interfaces::AcceptedDispatch,
    ) -> Result<(), WorkInterfaceError> {
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let machine = s.machine()?;
        s.commit("dispatch accepted", |s| {
            let record = &mut s.items[index].record;
            let binding = record
                .bindings
                .iter_mut()
                .find(|b| b.attempt.semantic_key == dispatch.key)
                .ok_or_else(|| {
                    WorkError::refused("the runtime result has no reserved assignment")
                })?;
            if binding
                .attempt
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime != &dispatch.binding.session.runtime)
                || binding.role != dispatch.role
                || binding.attempt.occurrence.is_some()
                || binding.attempt.released_at.is_some()
                || binding
                    .session
                    .as_ref()
                    .is_some_and(|id| id != &dispatch.binding.session)
            {
                return Err(WorkError::refused(
                    "the reserved assignment was released or bound elsewhere",
                ));
            }
            binding.session = Some(dispatch.binding.session.clone());
            binding.worktree = dispatch.binding.worktree.clone();
            let claim = record.claim.as_mut().ok_or_else(|| {
                WorkError::refused("the execution claim was released during dispatch")
            })?;
            if claim.machine != machine
                || claim
                    .session
                    .as_ref()
                    .is_some_and(|id| id != &dispatch.binding.session)
            {
                return Err(WorkError::refused(
                    "claimed elsewhere during runtime acceptance",
                ));
            }
            claim.session = Some(dispatch.binding.session.clone());
            Ok(())
        })?;
        Ok(())
    }

    fn reserve_task_run(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        request: &instrukt_runner::interfaces::TaskRunReservationRequest,
    ) -> Result<instrukt_runner::interfaces::ReservedTaskRun, WorkInterfaceError> {
        super::_tasks::reserve_task_run(self, project, todo, request)
    }

    fn cancel_unsent_task_run(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        key: &str,
        reason: &str,
    ) -> Result<bool, WorkInterfaceError> {
        super::_tasks::cancel_unsent_task_run(self, project, todo, key, reason)
    }

    fn active_task_bindings(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<ActiveTaskBinding>, WorkInterfaceError> {
        super::_tasks::active_task_bindings(self, project)
    }

    fn active_session_binding(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        session: &SessionRef,
    ) -> Result<Option<ActiveSessionBinding>, WorkInterfaceError> {
        super::_tasks::active_session_binding(self, project, todo, session)
    }

    fn owns_session(&self, session: &SessionRef) -> Result<bool, WorkInterfaceError> {
        let store = |error: String| WorkInterfaceError::Store { message: error };
        let Some(db) = instrukt_core::state_db::StateRead::open(&self.home)
            .map_err(|error| store(error.to_string()))?
        else {
            return Ok(false);
        };
        let owned: bool = db
            .conn()
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM session_bindings WHERE session = ?1
                    UNION ALL
                    SELECT 1 FROM todos WHERE claim_session = ?1
                )",
                [session.to_string()],
                |row| row.get(0),
            )
            .map_err(|error| store(error.to_string()))?;
        if owned {
            return Ok(true);
        }
        let has_open_tasks: bool = db
            .conn()
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM todos
                    WHERE kind = 'task' AND status NOT IN ('delivered', 'removed')
                )",
                [],
                |row| row.get(0),
            )
            .map_err(|error| store(error.to_string()))?;
        if !has_open_tasks {
            return Ok(false);
        }
        for project in _store::open_projects(&self.home)? {
            for item in _store::read_items(&self.home, &project)? {
                let record = &item.record;
                if record.kind != TodoKind::Task
                    || matches!(record.status, TodoStatus::Delivered | TodoStatus::Removed)
                {
                    continue;
                }
                if matches!(
                    super::_tasks::resolve_task_preparer(record, None),
                    TaskPreparerStatus::Resolved {
                        session: ref preparer,
                        ..
                    } if preparer == session
                ) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn project_keeper(
        &self,
        project: &ProjectSlug,
    ) -> Result<instrukt_core::todo_lists::Keeper, WorkInterfaceError> {
        Ok(self.keeper(project)?)
    }
}

impl ReflectionPass for ReflectionSession<'_> {
    fn pull_inbound(
        &mut self,
        standing: &MentionStandingMap,
        scope: &instrukt_runner::interfaces::ReflectionScope,
    ) -> Result<instrukt_runner::interfaces::InboundPull, WorkInterfaceError> {
        Ok(ReflectionSession::pull_inbound(self, standing, scope)?)
    }

    fn confirm_mention_handovers(
        &mut self,
        confirmed: &[ConfirmedMentionHandover],
    ) -> Result<(), WorkInterfaceError> {
        ReflectionSession::confirm_mention_handovers(self, confirmed)?;
        Ok(())
    }

    fn confirm_coreview_handovers(
        &mut self,
        confirmed: &[instrukt_runner::interfaces::ConfirmedCoreviewWake],
    ) -> Result<(), WorkInterfaceError> {
        ReflectionSession::confirm_coreview_handovers(self, confirmed)?;
        Ok(())
    }

    fn sync_reflection(self: Box<Self>) -> Result<ReflectionReport, WorkInterfaceError> {
        Ok((*self).finish()?)
    }
}

impl Reflection for Work {
    fn begin_pass<'a>(
        &'a self,
        project: &ProjectRef,
    ) -> Result<Box<dyn ReflectionPass + 'a>, WorkInterfaceError> {
        Ok(Box::new(ReflectionSession::begin(self, project)?))
    }

    fn refresh_mention(
        &self,
        project: &ProjectRef,
        todo_id: &str,
        comment_key: &str,
        now: Timestamp,
    ) -> Result<RefreshedMention, WorkInterfaceError> {
        Ok(Work::refresh_mention(
            self,
            project,
            todo_id,
            comment_key,
            now,
        )?)
    }
}

impl TaskFirings for Work {
    fn record_firing_started(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        occurrence: Timestamp,
        session: &SessionRef,
    ) -> Result<(), WorkInterfaceError> {
        super::_tasks::record_firing_started(self, project, todo, occurrence, session)
    }

    fn task_occurrence_standing(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        occurrence: Timestamp,
    ) -> Result<TaskOccurrenceStanding, WorkInterfaceError> {
        super::_tasks::task_occurrence_standing(self, project, todo, occurrence)
    }
}

impl FleetRecord for Work {
    fn runnable_remains(
        &self,
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        project: &ProjectSlug,
    ) -> Result<bool, WorkInterfaceError> {
        let path = std::path::PathBuf::from(tx.path().unwrap_or_default());
        Ok(_store::runnable_remains(tx, &path, project)?)
    }

    fn active_todo(
        &self,
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        project: &ProjectSlug,
        todo: &TodoSlug,
    ) -> Result<bool, WorkInterfaceError> {
        let path = std::path::PathBuf::from(tx.path().unwrap_or_default());
        Ok(_store::active_todo(tx, &path, project, todo)?)
    }

    fn has_manual_hold(
        &self,
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        project: &ProjectSlug,
    ) -> Result<bool, WorkInterfaceError> {
        let path = std::path::PathBuf::from(tx.path().unwrap_or_default());
        Ok(_store::has_manual_hold(tx, &path, project)?)
    }
}

impl AutomaticHolds for Work {
    fn set_automatic_hold(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        cause: &HoldCause,
    ) -> Result<(), WorkInterfaceError> {
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let held = s.items[index].record.hold.is_some();
        if held {
            tracing::debug!(
                event = "work_hold_kept",
                todo = %todo,
                "the todo is already on hold; the automatic hold adds nothing"
            );
            if matches!(cause, HoldCause::Anomaly { .. }) {
                return Ok(());
            }
        }
        if s.items[index].record.status == TodoStatus::StructuralHolder {
            return Err(WorkError::refused(format!(
                "`{todo}` is a structural holder; it carries no dispatch hold"
            ))
            .into());
        }
        let reason = match cause {
            HoldCause::TaskFailed { reason, .. } => format!("task failed: {reason}"),
            HoldCause::Anomaly { reason } => format!("anomaly: {reason}"),
        };
        let now = s.now;
        let id = s.items[index].record.id.clone();
        s.commit_with(
            "automatic hold",
            |s| {
                if !held {
                    let runner = Actor::Person {
                        name: RUNNER.to_owned(),
                    };
                    s.items[index].record.hold = Some(HoldRecord {
                        source: HoldSource::Automatic,
                        reason,
                        needs_human: true,
                        needs_human_by: runner.clone(),
                        needs_human_at: now,
                        by: runner,
                        at: now,
                    });
                }
                Ok(())
            },
            |tx| {
                instrukt_runner::dispatch::record_task_failure(
                    tx,
                    &project.slug,
                    id.as_str(),
                    cause,
                )?;
                Ok(())
            },
        )?;
        Ok(())
    }
}

impl RetentionPurge for Work {
    fn purge_expired(&self, project: &ProjectRef) -> Result<Vec<TodoSlug>, WorkInterfaceError> {
        let s = Session::open(self, project)?;
        Ok(s.purged.clone())
    }
}

impl OpenWorkSessions for Work {
    fn open_work_sessions(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<SessionRef>, WorkInterfaceError> {
        // The local record alone: no provider is asked and nothing is written,
        // so a project whose code is not on GitHub is answered too.
        Ok(_store::Store::new(
            &self.home().opened(instrukt_core::home::Opening::Quiet),
            &project.slug,
        )
        .open_work_sessions_at(Some(&project.root))?)
    }
}

impl WorkEvidence for Work {
    fn evidence(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
    ) -> Result<Option<TodoEvidence>, WorkInterfaceError> {
        if let Some(home) = self.elsewhere(project, todo)? {
            let view: super::TodoView = home.read(RemoteOperation::Show)?;
            return Ok(Some(to_evidence(view.record, view.expanded_prerequisites)));
        }
        let s = Session::open_read(self, project)?;
        let Some(index) = s.find(todo, true) else {
            return Ok(None);
        };
        let pull = s.items[index].reflection.pull;
        let record = s.items[index].record.clone();
        let prerequisites = expand(&s, &record);
        let owner_gate = owner_gate_for_todo(self.home(), project, pull)?;
        Ok(Some(to_evidence_with_gate(
            record,
            prerequisites,
            owner_gate,
        )))
    }

    fn evidence_by_id(
        &self,
        project: &ProjectRef,
        id: &TodoId,
    ) -> Result<Option<TodoEvidence>, WorkInterfaceError> {
        let s = Session::open_read(self, project)?;
        let Some(index) = s.find_id(id) else {
            return Ok(None);
        };
        let pull = s.items[index].reflection.pull;
        let record = s.items[index].record.clone();
        let prerequisites = expand(&s, &record);
        let owner_gate = owner_gate_for_todo(self.home(), project, pull)?;
        Ok(Some(to_evidence_with_gate(
            record,
            prerequisites,
            owner_gate,
        )))
    }

    fn local_evidence(
        &self,
        project: &ProjectRef,
        listed: &crate::evidence::ListedResources,
    ) -> Result<Vec<TodoEvidence>, WorkInterfaceError> {
        let worktrees: Vec<String> = listed
            .worktrees
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        let mut out = Vec::new();
        for item in _store::Store::new(self.home(), &project.slug)
            .items_naming(&worktrees, &listed.branches)?
        {
            let owner_gate = owner_gate_for_todo(self.home(), project, item.reflection.pull)?;
            out.push(to_evidence_with_gate(item.record, Vec::new(), owner_gate));
        }
        Ok(out)
    }
}

/// Core's todo-existence question for one project, answered by work without
/// taking the state writer lock or creating state files.
pub struct WorkExistence {
    work: std::sync::Arc<Work>,
    project: ProjectRef,
}

impl WorkExistence {
    pub fn new(work: std::sync::Arc<Work>, project: ProjectRef) -> Self {
        Self { work, project }
    }
}

impl TodoExistence for WorkExistence {
    fn todo_exists(&self, project: &ProjectSlug, slug: &TodoSlug) -> Result<bool, InterfaceError> {
        let failed = |message: String| InterfaceError {
            module: "todos",
            message,
        };
        if project != &self.project.slug {
            return Err(failed(format!(
                "work answers for {} here, not for {project}",
                self.project.slug
            )));
        }
        // A computer without a state database holds no work record: whether
        // the todo exists cannot be told here (`snippet-validation`, UC-SV7).
        if !self.work.home().state_db_file().exists() {
            return Err(failed(format!(
                "cannot tell whether todo `{slug}` exists: this computer holds no work record"
            )));
        }
        let items = _store::read_items_quiet(self.work.home(), &self.project.slug)
            .map_err(|e| failed(e.to_string()))?;
        Ok(_session::find_in(&items, slug, true)
            .is_some_and(|i| items[i].record.status != TodoStatus::Removed))
    }
}

impl TodoTargetWorkspace for Work {
    fn target_workspace(
        &self,
        project: &ProjectSlug,
        slug: &TodoSlug,
    ) -> Result<Option<TodoTargetRecord>, InterfaceError> {
        use instrukt_core::state_db::{
            StateDbError, StateRead,
            rusqlite::{OptionalExtension, params},
        };
        let failed = |message: String| InterfaceError {
            module: "todos",
            message,
        };
        // A documentation read inspects the work record; it never migrates it.
        let Some(state) = StateRead::open(&self.home().opened(instrukt_core::home::Opening::Quiet))
            .map_err(|e| failed(e.to_string()))?
        else {
            return Ok(None);
        };
        let Some((todo_id, delivered_commit)): Option<(String, Option<String>)> = state
            .conn()
            .query_row(
                "SELECT id, delivered_commit
                 FROM todos
                 WHERE project = ?1 AND slug = ?2
                 ORDER BY CASE WHEN status IN ('active', 'iceboxed', 'structural_holder') THEN 0 ELSE 1 END, rowid DESC
                 LIMIT 1",
                params![project.as_str(), slug.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(StateDbError::sqlite(state.path()))
            .map_err(|e| failed(e.to_string()))?
        else {
            // A todo recorded elsewhere has its checkout here while it runs
            // here.
            let runs_here = super::_hosted::hosted_here(&state, project, slug)
                .map_err(|e| failed(e.to_string()))?;
            return Ok(runs_here.then(TodoTargetRecord::default));
        };
        let branch: Option<String> = state
            .conn()
            .query_row(
                "SELECT json_extract(evidence, '$.branch')
                 FROM session_bindings
                 WHERE todo_id = ?1
                   AND json_extract(evidence, '$.assignment') = 'driver'
                   AND json_extract(evidence, '$.lane') = 'work'
                 ORDER BY attempt DESC
                 LIMIT 1",
                params![todo_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(StateDbError::sqlite(state.path()))
            .map_err(|e| failed(e.to_string()))?
            .flatten();
        let mut stmt = state
            .conn()
            .prepare("SELECT slug FROM todo_aliases WHERE todo_id = ?1 ORDER BY rowid")
            .map_err(StateDbError::sqlite(state.path()))
            .map_err(|e| failed(e.to_string()))?;
        let raw_slugs: Vec<String> = stmt
            .query_map(params![todo_id], |row| row.get::<_, String>(0))
            .map_err(StateDbError::sqlite(state.path()))
            .map_err(|e| failed(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StateDbError::sqlite(state.path()))
            .map_err(|e| failed(e.to_string()))?;
        let prior_slugs = raw_slugs
            .into_iter()
            .map(|alias| TodoSlug::parse(&alias).map_err(|e| failed(e.to_string())))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(TodoTargetRecord {
            branch,
            delivered_commit,
            prior_slugs,
        }))
    }
}

/// The record's prerequisites with structural holders expanded to the
/// todos whose milestones satisfy them.
pub(super) fn expand(s: &Session<'_>, record: &TodoRecord) -> Vec<Prerequisite> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    let mut stack: Vec<_> = record.after.iter().rev().cloned().collect();
    while let Some(reference) = stack.pop() {
        if seen.contains(&reference.id) {
            continue;
        }
        seen.push(reference.id.clone());
        let Some(prerequisite) = s.record_by_id(&reference.id) else {
            out.push(Prerequisite::Todo(reference.slug));
            continue;
        };
        match prerequisite.status {
            TodoStatus::StructuralHolder => {
                let children: Vec<TodoRecord> = s
                    .items
                    .iter()
                    .map(|it| it.record.clone())
                    .filter(|r| {
                        r.group.as_ref().is_some_and(|g| g.id == prerequisite.id)
                            && super::_graph::counts_as_member(r.status)
                    })
                    .collect();
                if children.is_empty() {
                    out.push(Prerequisite::EmptyHolder(prerequisite.slug));
                }
                stack.extend(children.into_iter().rev().map(|c| c.reference()));
            }
            TodoStatus::Delivered
                if super::_graph::is_completed_holder(
                    &prerequisite,
                    s.items.iter().map(|it| &it.record),
                ) =>
            {
                out.push(Prerequisite::DeliveredHolder {
                    id: prerequisite.id,
                    slug: prerequisite.slug,
                });
            }
            _ => {
                out.push(Prerequisite::Todo(prerequisite.slug));
            }
        }
    }
    out
}

/// Whether the todo waits on a person (`github-record`, the `Needs you`
/// marker): its hold waits on a person, or a current approval gate waits for a
/// human. Work decides this once; the board marker and workflow's assignment
/// relay it. `awaiting_human_approval` answers whether an approval gate waits
/// for a human under the configured `prd` and `task` approvers; it is asked
/// only when the shown status and hold leave that open.
pub(crate) fn waits_on_person<E>(
    shown: ShownStatus,
    hold_needs_human: bool,
    awaiting_human_approval: impl FnOnce() -> Result<bool, E>,
) -> Result<bool, E> {
    if shown == ShownStatus::Held && hold_needs_human {
        return Ok(true);
    }
    awaiting_human_approval()
}

pub(crate) fn owner_gate_for_todo(
    home: &instrukt_core::home::Home,
    project: &ProjectRef,
    pull_number: Option<u64>,
) -> Result<Option<crate::evidence::PullRequestOwnerGate>, WorkError> {
    let owner_approval_required =
        instrukt_core::config::Configuration::load(home, Some(&project.root))
            .and_then(|cfg| cfg.review_owner_approval())?;
    if let Some(pr) = pull_number {
        let (owner_gated, approved_heads) = super::review::_coreview_store::pull_owner_gate_facts(
            home,
            &project.slug,
            pr,
            owner_approval_required,
        )
        .map_err(|error| WorkError::refused(error.to_string()))?;
        Ok(Some(crate::evidence::PullRequestOwnerGate {
            owner_gated,
            approved_heads,
        }))
    } else if owner_approval_required {
        Ok(Some(crate::evidence::PullRequestOwnerGate {
            owner_gated: true,
            approved_heads: std::collections::BTreeSet::new(),
        }))
    } else {
        Ok(None)
    }
}

pub(crate) fn to_evidence(record: TodoRecord, prerequisites: Vec<Prerequisite>) -> TodoEvidence {
    to_evidence_with_gate(record, prerequisites, None)
}

pub(crate) fn to_evidence_with_gate(
    record: TodoRecord,
    prerequisites: Vec<Prerequisite>,
    owner_gate: Option<crate::evidence::PullRequestOwnerGate>,
) -> TodoEvidence {
    TodoEvidence {
        branch: record.branch.clone(),
        timing: super::_tasks::timing(&record, None),
        id: record.id,
        project: record.project,
        slug: record.slug,
        kind: record.kind,
        status: record.status,
        revision: record.revision,
        artifacts: record
            .artifacts
            .into_iter()
            .map(|a| ArtifactHistory {
                name: a.name,
                versions: a
                    .versions
                    .into_iter()
                    .map(|v| ArtifactVersion {
                        digest: v.digest,
                        writer: v.writer,
                        created: v.created,
                        derived_from: v.derived_from,
                        sequence: v.sequence,
                        grounding: v.grounding,
                    })
                    .collect(),
            })
            .collect(),
        stamps: record.stamps,
        claim: record.claim.map(|c| ClaimRecord {
            session: c.session,
            at: c.at,
        }),
        bindings: record
            .bindings
            .into_iter()
            .map(|b| RoleBinding {
                role: b.role,
                session: b.session,
                worktree: b.worktree,
                attempt: b.attempt,
            })
            .collect(),
        hold: record.hold,
        prerequisites,
        delivery: record.delivery.map(|d| d.commit),
        owner_gate,
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use instrukt_core::ids::{RoleName, SessionRef};
    use instrukt_runner::interfaces::{AssignmentKind, TodoKind};

    use super::super::_model::Binding;
    use super::super::_tasks::tests::{released_child_binding, task_record};
    use super::{ShownStatus, record_role_sessions, waits_on_person};
    use crate::evidence::{
        Actor, PreparationReview, ReviewVerdict, StampFact, TodoEvidence, TodoStatus,
        artifact_names,
    };
    use crate::workflow::_testing::{digest, todo};
    use crate::workflow::waiting_for_human_approval;

    fn waits(evidence: &TodoEvidence) -> bool {
        let shown = ShownStatus::of(evidence.status, evidence.hold.is_some());
        let hold_needs_human = evidence.hold.as_ref().is_some_and(|h| h.needs_human);
        let Ok(waits) = waits_on_person(shown, hold_needs_human, || {
            Ok::<_, Infallible>(waiting_for_human_approval(evidence, false))
        });
        waits
    }

    #[test]
    fn an_unheld_active_todo_without_an_approval_gate_does_not_wait_on_a_person() {
        assert!(!waits(&todo(TodoKind::Change).build()));
    }

    #[test]
    fn a_person_held_active_todo_waits_on_a_person() {
        assert!(waits(&todo(TodoKind::Change).held_for_person().build()));
    }

    #[test]
    fn a_condition_held_active_todo_without_an_approval_gate_does_not_wait_on_a_person() {
        assert!(!waits(&todo(TodoKind::Change).held_for_condition().build()));
    }

    #[test]
    fn a_condition_held_active_todo_with_an_open_approval_gate_waits_on_a_person() {
        let record = todo(TodoKind::Feature)
            .held_for_condition()
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::PRD_REVIEW_FINDINGS, "ok")
            .stamped(StampFact::PreparationVerdict {
                phase: PreparationReview::PrdReview,
                verdict: ReviewVerdict::Approve,
                target: digest("prd-v1"),
                report: digest("ok"),
            })
            .build();
        assert!(waits(&record));
    }

    #[test]
    fn a_delivered_todo_does_not_wait_on_a_person() {
        let record = todo(TodoKind::Change)
            .held_for_person()
            .status(TodoStatus::Delivered)
            .build();
        assert!(!waits(&record));
    }

    #[test]
    fn a_person_hold_waits_without_asking_about_approval_while_a_condition_hold_asks() {
        assert_eq!(
            waits_on_person(ShownStatus::Held, true, || Err(())),
            Ok(true)
        );
        assert_eq!(
            waits_on_person(ShownStatus::Held, false, || Err(())),
            Err(())
        );
        assert_eq!(
            waits_on_person(ShownStatus::Active, false, || Err(())),
            Err(())
        );
    }

    #[test]
    fn an_unapproved_reviewed_prd_waits_on_a_person() {
        let reviewed = todo(TodoKind::Feature)
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::PRD_REVIEW_FINDINGS, "ok")
            .stamped(StampFact::PreparationVerdict {
                phase: PreparationReview::PrdReview,
                verdict: ReviewVerdict::Approve,
                target: digest("prd-v1"),
                report: digest("ok"),
            })
            .build();
        assert!(waits(&reviewed));
        assert!(!waits(&todo(TodoKind::Feature).build()));
    }

    fn bound(role: &str, session: &str, assignment: AssignmentKind) -> Binding {
        let mut binding = released_child_binding(SessionRef::parse(session).unwrap());
        binding.role = RoleName::parse(role).unwrap();
        binding.attempt.assignment = assignment;
        binding
    }

    #[test]
    fn a_todos_own_sessions_follow_their_roles_and_the_workers_it_delegated_to_do_not() {
        let mut change = task_record(
            Actor::Session(SessionRef::parse("t3:lead").unwrap()),
            vec![
                bound("todo-owner", "t3:first-lead", AssignmentKind::Driver),
                bound("builder", "t3:builder", AssignmentKind::Child),
                bound("todo-owner", "t3:lead", AssignmentKind::Driver),
            ],
        );
        change.kind = TodoKind::Change;
        let preparer = SessionRef::parse("t3:preparer").unwrap();
        let task = task_record(
            Actor::Session(preparer.clone()),
            vec![
                bound("todo-owner", "t3:lead", AssignmentKind::Driver),
                released_child_binding(preparer),
            ],
        );
        let mut delivered = change.clone();
        delivered.status = TodoStatus::Delivered;
        let followed = [change, task, delivered].map(|record| {
            record_role_sessions(&record, &record.project)
                .iter()
                .map(|held| format!("{} {}", held.role, held.session))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            followed,
            [
                vec!["todo-owner t3:lead".to_owned()],
                vec![
                    "todo-owner t3:lead".to_owned(),
                    "task-preparer t3:preparer".to_owned()
                ],
                vec![],
            ]
        );
    }
}
