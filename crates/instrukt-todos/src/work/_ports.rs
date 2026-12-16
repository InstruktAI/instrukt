//! Work's implementations of the interfaces other contexts declare: the
//! runner's work interfaces, workflow's evidence read and core's todo
//! existence.

use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::interfaces::{InterfaceError, TodoExistence};
use instrukt_runner::interfaces::{
    ActiveTodoSummary, AssignmentKind, AutomaticHolds, ClaimOutcome, Claimant, Claims,
    ConfirmedMentionHandover, Firing, FleetRecord, HoldCause, MentionStandingMap, OpenWorkSessions,
    OutstandingTaskRun, Pickup, PickupCandidate, ProjectRef, Reflection, ReflectionPass,
    ReflectionReport, RefreshedMention, RetentionPurge, SessionBinding, SessionBindings,
    SessionOwner, TaskFirings, TaskOutcome, TaskPreparerStatus, TaskTiming, TodoKind,
    WorkInterfaceError,
};
use jiff::Timestamp;

use super::_envelope::ShownStatus;
use super::_error::WorkError;
use super::_model::{Binding, Claim, TodoId, TodoRecord};
use super::_reflection_session::ReflectionSession;
use super::_session::{self, Session};
use super::_store;
use super::Work;
use crate::evidence::{
    Actor, ArtifactHistory, ArtifactVersion, ClaimRecord, HoldRecord, HoldSource, Prerequisite,
    RoleBinding, StampFact, StampRecord, TaskResult, TodoEvidence, TodoStatus, WorkEvidence,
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
                timing: timing(&record, selected_runtime.as_ref()),
                kind: record.kind,
                todo: record.slug,
            })
            .collect())
    }

    fn active_unheld_todos(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<ActiveTodoSummary>, WorkInterfaceError> {
        let s = Session::open_read(self, project)?;
        let mut out = Vec::new();
        for item in &s.items {
            let record = &item.record;
            if record.status != TodoStatus::Active || record.hold.is_some() {
                continue;
            }
            if s.store.withdrawal_intent(&record.id)?.is_some() {
                continue;
            }
            out.push(ActiveTodoSummary {
                id: record.id.as_str().to_owned(),
                slug: record.slug.clone(),
                kind: record.kind,
                claimed_session: record.claim.as_ref().and_then(|c| c.session.clone()),
                has_claim: record.claim.is_some(),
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
            require_task_preparer(record, None, caller)?;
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
        || old.attempt.semantic_key.starts_with("instrukt:task:")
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
fn admitted(
    s: &Session<'_>,
    index: usize,
    machine: &instrukt_core::machine::MachineId,
    holds: impl Fn(&Binding) -> bool,
) -> Result<(), &'static str> {
    let Some((live, withdrawing)) = s.confirmed(index).map_err(|_| "cannot be read back")? else {
        return Err("is gone from this computer's record");
    };
    if withdrawing {
        return Err("belongs to a todo whose withdrawal is releasing its working resources");
    }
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

pub(super) fn matches_driver_role(bound: &RoleName, requested: &RoleName) -> bool {
    bound == requested
        || (requested.as_str() == "todo-orchestrator" && bound.as_str() == "work-orchestrator")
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
        occurrence: Option<Timestamp>,
        lane: &instrukt_runner::interfaces::Lane,
    ) -> Result<instrukt_runner::interfaces::DispatchReservation, WorkInterfaceError> {
        use instrukt_runner::interfaces::{AssignmentKind, DispatchReservation};
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        // A start or follow-up on a todo whose working resources are being
        // released would run in a worktree that is going.
        s.refuse_withdrawing(index)?;
        let machine = s.machine()?;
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
        if occurrence.is_none()
            && let Some(retained) = record
                .bindings
                .iter()
                .rev()
                .find(|b| {
                    matches_driver_role(&b.role, role)
                        && b.attempt.assignment == AssignmentKind::Driver
                        && b.attempt.lane == Some(*lane)
                        && b.session.is_some()
                        && b.worktree.as_ref().is_some_and(|tree| tree.is_dir())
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
            if instrukt_core::git::succeeds(
                &project.root,
                [
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )? {
                return Err(WorkError::refused(format!(
                    "todo branch `{branch}` already exists; no replacement worktree is created"
                )));
            }
            let (from, base) = super::_attempts::phase_base(&project.root, &branch)?;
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
            b.role == *role
                && b.attempt.released_at.is_none()
                && b.attempt
                    .runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime != &selected_runtime)
        }) {
            return Err(WorkError::refused("retained dispatch belongs to another runtime; reconcile that assignment before retrying").into());
        }
        let task_key = occurrence.map(|at| {
            instrukt_runner::keyed::task_key(project.slug.as_str(), record.id.as_str(), at)
        });
        let is_legacy_driver_pending = |b: &Binding| -> bool {
            role.as_str() == "todo-orchestrator"
                && matches!(
                    b.role.as_str(),
                    "prepare-orchestrator" | "work-orchestrator"
                )
                && b.attempt.assignment == AssignmentKind::Driver
        };
        if let Some(pending) = record.bindings.iter().find(|b| {
            b.attempt.released_at.is_none() && b.session.is_none() && !is_legacy_driver_pending(b)
        }) {
            if &pending.role != role || pending.attempt.occurrence != occurrence {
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
        if let Some(active) = record.bindings.iter().rev().find(|b| {
            &b.role == role
                && b.attempt.released_at.is_none()
                && (occurrence.is_none() || Some(&b.attempt.semantic_key) == task_key.as_ref())
        }) && let Some(session) = &active.session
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
        let key = task_key.unwrap_or_else(|| {
            instrukt_runner::keyed::todo_key(
                project.slug.as_str(),
                record.id.as_str(),
                role.as_str(),
                number,
            )
        });
        let binding = Binding {
            role: role.clone(),
            session: None,
            worktree: None,
            attempt: super::_model::Attempt {
                number,
                semantic_key: key.clone(),
                occurrence,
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
                assignment: if occurrence.is_some() {
                    AssignmentKind::Task
                } else {
                    AssignmentKind::Driver
                },
                ..Default::default()
            },
        };
        let now = s.now;
        s.commit("dispatch reserved", |s| {
            let record = &mut s.items[index].record;
            // Retire any legacy prepare-orchestrator driver binding (and any
            // unbound legacy work-orchestrator reservation) when the unified
            // todo-orchestrator takes over on `<slug>/work`.
            if role.as_str() == "todo-orchestrator" {
                for b in &mut record.bindings {
                    if b.attempt.assignment == AssignmentKind::Driver
                        && b.attempt.released_at.is_none()
                        && (b.role.as_str() == "prepare-orchestrator"
                            || (b.role.as_str() == "work-orchestrator" && b.session.is_none()))
                    {
                        b.attempt.released_at = Some(now);
                    }
                }
            }
            record.bindings.push(binding);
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
            .find(|b| matches_driver_role(&b.role, role))
            .map(|b| b.binding))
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
                "SELECT b.semantic_key,t.project,b.worktree FROM session_bindings b JOIN todos t ON t.id=b.todo_id WHERE b.session=?1 AND b.released_at IS NULL",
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
        s.refuse_withdrawing(index)?;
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
        let actor = Actor::Session(dispatch.binding.session.clone());
        let (model, model_provenance) = s.model_of(&actor);
        let now = s.now;
        let fingerprint = instrukt_core::publication::EvalFingerprint::current(self.home())
            .map_err(WorkError::from)?
            .map(|f| f.fingerprint);
        if let Some(occurrence) = dispatch.occurrence {
            let validated = super::_attempts::validate_task_run_start(
                &s,
                index,
                &dispatch.binding.session,
                Some(occurrence),
                Some(&dispatch.key),
            )?;
            s.commit("task dispatch accepted", |s| {
                let record = &mut s.items[index].record;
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
                if !validated.already_recorded {
                    let sequence = record.next_sequence();
                    record.stamps.push(StampRecord {
                        source_comment_key: None,
                        fact: StampFact::TaskFiringStarted {
                            occurrence: validated.occurrence,
                        },
                        at: now,
                        actor,
                        role: validated.role.or_else(|| Some(dispatch.role.clone())),
                        model,
                        model_provenance,
                        eval_fingerprint: fingerprint,
                        human_involved: None,
                        sequence,
                    });
                }
                Ok(())
            })?;
            return Ok(());
        }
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
                || !matches_driver_role(&binding.role, &dispatch.role)
                || binding.attempt.occurrence != dispatch.occurrence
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
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        s.refuse_withdrawing(index)?;
        let machine = s.machine()?;
        let selected_runtime = instrukt_core::ids::RuntimeName::parse(
            s.config.runner_runtime().map_err(WorkError::from)?.name(),
        )
        .map_err(|e| WorkError::refused(e.to_string()))?;
        let record = &s.items[index].record;
        if record.kind != TodoKind::Task {
            return Err(WorkError::refused(format!("`{todo}` is not a task")).into());
        }
        if record.status != TodoStatus::Active || record.hold.is_some() {
            return Err(WorkError::refused(format!(
                "`{todo}` is not active and unheld; cannot reserve task occurrence"
            ))
            .into());
        }
        super::_attempts::require_prerequisites_delivered(&s, record)?;
        let approved =
            crate::workflow::authorized_task_plan(&to_evidence(record.clone(), Vec::new()))
                .ok_or_else(|| {
                    WorkError::refused(format!(
                        "`{todo}` has no current human approval for its `task-plan`"
                    ))
                })?;
        if approved != request.plan {
            return Err(WorkError::refused(format!(
                "`{todo}` authorized `task-plan` changed before reservation"
            ))
            .into());
        }
        require_task_preparer(record, Some(&selected_runtime), &request.writer)?;
        if let Some(claim) = &record.claim
            && (claim.machine != machine || claim.session.is_some())
        {
            return Err(WorkError::refused(format!(
                "`{todo}` is claimed elsewhere; cannot reserve task occurrence"
            ))
            .into());
        }
        // Check for existing unreleased Task binding.
        if let Some(existing) = record.bindings.iter().rev().find(|b| {
            b.attempt.assignment == AssignmentKind::Task && b.attempt.released_at.is_none()
        }) {
            if existing.attempt.occurrence == Some(request.occurrence)
                && existing.session.as_ref() == Some(&request.writer)
                && existing.attempt.authorized_plan_digest.as_deref()
                    == Some(request.plan.digest.as_str())
                && existing.attempt.authorized_plan_sequence == Some(request.plan.sequence)
            {
                return Ok(instrukt_runner::interfaces::ReservedTaskRun {
                    todo_id: record.id.clone(),
                    key: existing.attempt.semantic_key.clone(),
                    occurrence: request.occurrence,
                    writer: request.writer.clone(),
                    role: existing.role.clone(),
                    plan: request.plan.clone(),
                    timing_basis: existing
                        .attempt
                        .timing_basis
                        .clone()
                        .unwrap_or_else(|| request.timing_basis.clone()),
                });
            }
            return Err(WorkError::refused(format!(
                "unresolved task assignment `{}` must be reconciled first",
                existing.attempt.semantic_key
            ))
            .into());
        }
        // Reject if any prior firing has no outcome yet.
        let latest_unresolved = record
            .stamps
            .iter()
            .rev()
            .find_map(|st| match &st.fact {
                StampFact::TaskFiringStarted { occurrence } => Some(*occurrence),
                _ => None,
            })
            .is_some_and(|occ| {
                !record.stamps.iter().any(|st| {
                    matches!(
                        &st.fact,
                        StampFact::TaskOutcome { occurrence: o, .. } if *o == occ
                    )
                })
            });
        if latest_unresolved {
            return Err(WorkError::refused(format!(
                "`{todo}` has an unresolved firing; cannot reserve a new occurrence"
            ))
            .into());
        }
        let todo_id = record.id.clone();
        let key = instrukt_runner::keyed::task_key(
            project.slug.as_str(),
            todo_id.as_str(),
            request.occurrence,
        );
        if record
            .bindings
            .iter()
            .any(|b| b.attempt.semantic_key == key && b.attempt.no_start_reason.is_none())
        {
            return Err(WorkError::refused(format!(
                "occurrence `{}` was already reserved for `{todo}`",
                request.occurrence
            ))
            .into());
        }
        let number = record
            .bindings
            .iter()
            .filter(|b| b.role == request.role)
            .map(|b| b.attempt.number)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| WorkError::refused("role attempt counter is exhausted"))?;
        let binding = Binding {
            role: request.role.clone(),
            session: Some(request.writer.clone()),
            worktree: None,
            attempt: super::_model::Attempt {
                number,
                semantic_key: key.clone(),
                occurrence: Some(request.occurrence),
                runtime: Some(selected_runtime),
                lane: Some(instrukt_runner::interfaces::Lane::TaskRun),
                assignment: AssignmentKind::Task,
                authorized_plan_digest: Some(request.plan.digest.clone()),
                authorized_plan_sequence: Some(request.plan.sequence),
                timing_basis: Some(request.timing_basis.clone()),
                ..Default::default()
            },
        };
        let now = s.now;
        s.commit("task occurrence reserved", |s| {
            let record = &mut s.items[index].record;
            if record.claim.is_none() {
                record.claim = Some(Claim {
                    machine: machine.clone(),
                    session: None,
                    at: now,
                });
            }
            record.bindings.push(binding);
            Ok(())
        })?;
        admitted(&s, index, &machine, |b| {
            b.attempt.semantic_key == key
                && b.attempt.assignment == AssignmentKind::Task
                && b.attempt.released_at.is_none()
                && b.session.as_ref() == Some(&request.writer)
        })
        .map_err(|why| {
            WorkError::refused(format!(
                "the task occurrence reservation {why}; no runtime wake was attempted"
            ))
        })?;
        Ok(instrukt_runner::interfaces::ReservedTaskRun {
            todo_id,
            key,
            occurrence: request.occurrence,
            writer: request.writer.clone(),
            role: request.role.clone(),
            plan: request.plan.clone(),
            timing_basis: request.timing_basis.clone(),
        })
    }

    fn cancel_unsent_task_run(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        key: &str,
        reason: &str,
    ) -> Result<bool, WorkInterfaceError> {
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let machine = s.machine()?;
        let record = &s.items[index].record;
        let Some(binding) = record.bindings.iter().find(|b| {
            b.attempt.semantic_key == key
                && b.attempt.assignment == AssignmentKind::Task
                && b.attempt.released_at.is_none()
        }) else {
            return Ok(false);
        };
        let Some(occurrence) = binding.attempt.occurrence else {
            return Ok(false);
        };
        // Never retire a reservation that already recorded a start or moved its
        // claim to a session.
        if record.stamps.iter().any(|st| {
            matches!(
                &st.fact,
                StampFact::TaskFiringStarted { occurrence: o } if *o == occurrence
            )
        }) {
            return Ok(false);
        }
        if record
            .claim
            .as_ref()
            .is_some_and(|c| c.machine != machine || c.session.is_some())
        {
            return Ok(false);
        }
        let now = s.now;
        let reason_text = reason.to_owned();
        s.commit("unsent task occurrence retired", |s| {
            let record = &mut s.items[index].record;
            if let Some(binding) = record.bindings.iter_mut().find(|b| {
                b.attempt.semantic_key == key
                    && b.attempt.assignment == AssignmentKind::Task
                    && b.attempt.released_at.is_none()
            }) {
                // Detach session/runtime from the retired unsent reservation so
                // SQLite's UNIQUE(runtime, semantic_key) does not block a later
                // newly approved plan for the same occurrence while keeping
                // this released binding's audit evidence intact.
                binding.session = None;
                binding.attempt.runtime = None;
                binding.attempt.released_at = Some(now);
                binding.attempt.no_start_reason = Some(reason_text);
            }
            if record
                .claim
                .as_ref()
                .is_some_and(|c| c.machine == machine && c.session.is_none())
            {
                record.claim = None;
            }
            Ok(())
        })?;
        Ok(true)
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
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let machine = s.machine()?;
        let validated =
            super::_attempts::validate_task_run_start(&s, index, session, Some(occurrence), None)?;
        let now = s.now;
        let actor = Actor::Session(session.clone());
        let fingerprint = instrukt_core::publication::EvalFingerprint::current(self.home())
            .map_err(WorkError::from)?
            .map(|f| f.fingerprint);
        let (model, model_provenance) = s.model_of(&actor);
        s.commit("task firing started", |s| {
            let record = &mut s.items[index].record;
            match &mut record.claim {
                Some(claim) if claim.machine == machine && claim.session.is_none() => {
                    claim.session = Some(session.clone());
                }
                None => {
                    record.claim = Some(Claim {
                        machine,
                        session: Some(session.clone()),
                        at: now,
                    });
                }
                _ => {}
            }
            if !validated.already_recorded {
                let sequence = record.next_sequence();
                record.stamps.push(StampRecord {
                    source_comment_key: None,
                    fact: StampFact::TaskFiringStarted {
                        occurrence: validated.occurrence,
                    },
                    at: now,
                    actor,
                    model,
                    eval_fingerprint: fingerprint,
                    role: validated.role,
                    human_involved: None,
                    sequence,
                    model_provenance,
                });
            }
            Ok(())
        })?;
        Ok(())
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
                    s.items[index].record.hold = Some(HoldRecord {
                        source: HoldSource::Automatic,
                        reason,
                        by: Actor::Person {
                            name: RUNNER.to_owned(),
                        },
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
        let (items, _) = _store::read_existence_state(self.work.home(), &self.project.slug)
            .map_err(|e| failed(e.to_string()))?;
        Ok(_session::find_in(&items, slug, true)
            .is_some_and(|i| items[i].record.status != TodoStatus::Removed))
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
        if prerequisite.status != TodoStatus::StructuralHolder {
            out.push(Prerequisite::Todo(prerequisite.slug));
            continue;
        }
        let children: Vec<TodoRecord> = s
            .items
            .iter()
            .map(|it| it.record.clone())
            .filter(|r| r.group.as_ref().is_some_and(|g| g.id == prerequisite.id))
            .collect();
        if children.is_empty() {
            out.push(Prerequisite::EmptyHolder(prerequisite.slug));
        }
        stack.extend(children.into_iter().rev().map(|c| c.reference()));
    }
    out
}

/// Whether the todo waits on a person (`github-record`, the `Needs you`
/// marker): it shows as held, or a current approval gate waits for a
/// human. Work decides this once; the board marker and workflow's
/// assignment relay it. `awaiting_human_approval` answers whether an
/// approval gate waits for a human under the configured `prd` and `task`
/// approvers; it is asked only when the shown status leaves that open.
pub(crate) fn waits_on_person<E>(
    shown: ShownStatus,
    awaiting_human_approval: impl FnOnce() -> Result<bool, E>,
) -> Result<bool, E> {
    if shown == ShownStatus::Held {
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
        timing: timing(&record, None),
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
            .filter_map(|b| {
                Some(RoleBinding {
                    role: b.role,
                    binding: SessionBinding {
                        title: b.attempt.native_placement.as_ref().map(|p| p.title.clone()),
                        key: b.attempt.semantic_key.clone(),
                        session: b.session?,
                        worktree: b.worktree,
                    },
                    attempt: b.attempt,
                })
            })
            .collect(),
        hold: record.hold,
        prerequisites,
        delivery: record.delivery.map(|d| d.commit),
        owner_gate,
    }
}

/// Verifies that `record` resolves unambiguously to `caller` (optionally on
/// `selected_runtime`) and returns the resolved role evidence if any.
pub(super) fn require_task_preparer(
    record: &TodoRecord,
    selected_runtime: Option<&instrukt_core::ids::RuntimeName>,
    caller: &SessionRef,
) -> Result<Option<RoleName>, WorkError> {
    match resolve_task_preparer(record, selected_runtime) {
        TaskPreparerStatus::Resolved { session, role } if &session == caller => Ok(role),
        TaskPreparerStatus::Resolved { session, .. } => Err(WorkError::refused(format!(
            "task `{}` belongs to preparing session `{session}`, not `{caller}`",
            record.slug
        ))),
        TaskPreparerStatus::StillOpen { role, attempt, .. } => Err(WorkError::refused(format!(
            "preparation attempt {role}/{attempt} is still open"
        ))),
        TaskPreparerStatus::Missing { reason } | TaskPreparerStatus::Conflicting { reason } => {
            Err(WorkError::refused(reason))
        }
        TaskPreparerStatus::WrongRuntime {
            session,
            expected_runtime,
        } => Err(WorkError::refused(format!(
            "preparer `{session}` does not match runtime `{expected_runtime}`"
        ))),
    }
}

/// Resolves the preparing session that owns `record`'s current `task-plan`
/// version from retained evidence without normalizing native IDs or inferring
/// ownership from creator, approver, parent, or most recent role.
pub(super) fn resolve_task_preparer(
    record: &TodoRecord,
    selected_runtime: Option<&instrukt_core::ids::RuntimeName>,
) -> TaskPreparerStatus {
    if let Some(open) = record.bindings.iter().find(|b| b.is_open_role_attempt()) {
        return TaskPreparerStatus::StillOpen {
            role: open.role.clone(),
            attempt: open.attempt.number,
            session: open.session.clone(),
        };
    }
    let Some(version) = record
        .artifact(crate::evidence::artifact_names::TASK_PLAN)
        .and_then(|artifact| artifact.versions.last())
    else {
        return TaskPreparerStatus::Missing {
            reason: "task has no `task-plan` artifact".into(),
        };
    };
    let Actor::Session(writer) = &version.writer else {
        return TaskPreparerStatus::Missing {
            reason: "current `task-plan` version has no recorded session writer".into(),
        };
    };
    if let Some(expected) = selected_runtime
        && &writer.runtime != expected
    {
        return TaskPreparerStatus::WrongRuntime {
            session: writer.clone(),
            expected_runtime: expected.as_str().to_owned(),
        };
    }
    // Verify against any completed/retained delegated child preparation attempt
    // covering this `task-plan` version (exact SessionRef equality only).
    let covering_child = record.bindings.iter().rev().find(|b| {
        b.attempt.assignment == AssignmentKind::Child
            && b.attempt.failed_at.is_none()
            && b.attempt.no_start_reason.is_none()
            && b.attempt
                .completion_sequence
                .is_none_or(|seq| seq >= version.sequence)
    });
    if let Some(child) = covering_child {
        match &child.session {
            Some(bound) if bound == writer => {
                if child
                    .attempt
                    .runtime
                    .as_ref()
                    .is_some_and(|rt| rt != &writer.runtime)
                {
                    return TaskPreparerStatus::Conflicting {
                        reason: format!(
                            "retained preparation binding {}/{} runtime conflicts with writer `{writer}`",
                            child.role, child.attempt.number
                        ),
                    };
                }
                return TaskPreparerStatus::Resolved {
                    session: writer.clone(),
                    role: Some(child.role.clone()),
                };
            }
            Some(bound) => {
                return TaskPreparerStatus::Conflicting {
                    reason: format!(
                        "retained delegated preparation binding {}/{} names `{bound}` but current `task-plan` writer is `{writer}`",
                        child.role, child.attempt.number
                    ),
                };
            }
            None => {
                return TaskPreparerStatus::Conflicting {
                    reason: format!(
                        "retained delegated preparation binding {}/{} has no recorded session",
                        child.role, child.attempt.number
                    ),
                };
            }
        }
    }
    // Verify against a matching retained non-task binding (released driver or
    // earlier child) when present.
    if let Some(matching) = record.bindings.iter().rev().find(|b| {
        b.attempt.assignment != AssignmentKind::Task
            && b.attempt.failed_at.is_none()
            && b.attempt.no_start_reason.is_none()
            && b.session.as_ref() == Some(writer)
    }) {
        if matching
            .attempt
            .runtime
            .as_ref()
            .is_some_and(|rt| rt != &writer.runtime)
        {
            return TaskPreparerStatus::Conflicting {
                reason: format!(
                    "retained binding {}/{} runtime conflicts with writer `{writer}`",
                    matching.role, matching.attempt.number
                ),
            };
        }
        return TaskPreparerStatus::Resolved {
            session: writer.clone(),
            role: Some(matching.role.clone()),
        };
    }
    // If an unreleased driver binding exists for a different session, treat as
    // conflicting evidence rather than silently choosing one.
    if let Some(driver) = record.bindings.iter().rev().find(|b| {
        b.attempt.assignment == AssignmentKind::Driver
            && b.attempt.released_at.is_none()
            && b.attempt.failed_at.is_none()
            && b.session.as_ref().is_some_and(|s| s != writer)
    }) {
        return TaskPreparerStatus::Conflicting {
            reason: format!(
                "active driver binding {}/{} names `{}` but current `task-plan` writer is `{writer}`",
                driver.role,
                driver.attempt.number,
                driver
                    .session
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default()
            ),
        };
    }
    // Direct preparation with no separate preparation attempt binding.
    TaskPreparerStatus::Resolved {
        session: writer.clone(),
        role: None,
    }
}

/// The unreleased `AssignmentKind::Task` binding on `record`, if any.
pub(super) fn outstanding_task_run(record: &TodoRecord) -> Option<OutstandingTaskRun> {
    let binding = record.bindings.iter().rev().find(|b| {
        b.attempt.assignment == AssignmentKind::Task && b.attempt.released_at.is_none()
    })?;
    let occurrence = binding.attempt.occurrence?;
    let legacy_launch =
        binding.attempt.authorized_plan_digest.is_none() && binding.role.as_str() == "task-runner";
    Some(OutstandingTaskRun {
        occurrence,
        semantic_key: binding.attempt.semantic_key.clone(),
        session: binding.session.clone(),
        role: binding.role.clone(),
        plan_digest: binding.attempt.authorized_plan_digest.clone(),
        plan_sequence: binding.attempt.authorized_plan_sequence,
        legacy_launch,
    })
}

/// A task's optional schedule, last firing, outstanding run, and resolved
/// preparer identity. Returned for every `TodoKind::Task` and `None` for other
/// kinds.
fn timing(
    record: &TodoRecord,
    selected_runtime: Option<&instrukt_core::ids::RuntimeName>,
) -> Option<TaskTiming> {
    if record.kind != TodoKind::Task {
        return None;
    }
    let last_fired = record
        .stamps
        .iter()
        .rev()
        .find_map(|stamp| match &stamp.fact {
            StampFact::TaskFiringStarted { occurrence } => Some(Firing {
                occurrence: *occurrence,
                started: stamp.at,
                session: match &stamp.actor {
                    Actor::Session(s) => Some(s.clone()),
                    _ => None,
                },
                outcome: record.stamps.iter().rev().find_map(|s| match &s.fact {
                    StampFact::TaskOutcome {
                        occurrence: o,
                        result,
                        reason,
                    } if o == occurrence => Some(match result {
                        TaskResult::Success => TaskOutcome::Success,
                        TaskResult::Error => TaskOutcome::Error {
                            reason: reason.clone(),
                        },
                    }),
                    _ => None,
                }),
            }),
            _ => None,
        });
    Some(TaskTiming {
        todo_id: record.id.clone(),
        schedule: record.schedule.clone(),
        catch_up: record.catch_up,
        last_fired,
        outstanding: outstanding_task_run(record),
        preparer: resolve_task_preparer(record, selected_runtime),
    })
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use instrukt_runner::interfaces::TodoKind;

    use super::{ShownStatus, waits_on_person};
    use crate::evidence::{
        PreparationReview, ReviewVerdict, StampFact, TodoEvidence, TodoStatus, artifact_names,
    };
    use crate::workflow::_testing::{digest, todo};
    use crate::workflow::waiting_for_human_approval;

    fn waits(evidence: &TodoEvidence) -> bool {
        let shown = ShownStatus::of(evidence.status, evidence.hold.is_some());
        let Ok(waits) = waits_on_person(shown, || {
            Ok::<_, Infallible>(waiting_for_human_approval(evidence, false))
        });
        waits
    }

    #[test]
    fn a_hold_waits_on_a_person_while_the_todo_shows_as_held() {
        let held = todo(TodoKind::Change).held().build();
        assert!(waits(&held));

        let delivered = todo(TodoKind::Change)
            .held()
            .status(TodoStatus::Delivered)
            .build();
        assert!(!waits(&delivered));
    }

    #[test]
    fn a_todo_shown_as_held_waits_without_asking_about_approval() {
        assert_eq!(waits_on_person(ShownStatus::Held, || Err(())), Ok(true));
        assert_eq!(waits_on_person(ShownStatus::Active, || Err(())), Err(()));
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

    #[test]
    fn resolve_task_preparer_distinguishes_direct_delegated_conflict_wrong_runtime_and_open() {
        use super::{resolve_task_preparer, timing};
        use crate::work::_model::{Artifact, Attempt, Binding, TodoId, TodoRecord, Version};
        use instrukt_core::ids::{ProjectSlug, RoleName, RuntimeName, SessionRef, TodoSlug};
        use instrukt_runner::interfaces::{AssignmentKind, CatchUp, TaskPreparerStatus};

        let ts: jiff::Timestamp = "2030-01-06T08:00:00Z".parse().unwrap();
        let t3 = RuntimeName::parse("t3").unwrap();
        let prep_sess = SessionRef::parse("t3:prep-1").unwrap();
        let prefixed_sess = SessionRef::parse("t3:thread:prep-1").unwrap();
        let other_rt = SessionRef::parse("codex:prep-1").unwrap();

        let make_task = |writer: crate::evidence::Actor, bindings: Vec<Binding>| TodoRecord {
            schema: 1,
            id: TodoId::parse("0123456789abcdef0123456789abcdef").unwrap(),
            project: ProjectSlug::parse("demo").unwrap(),
            slug: TodoSlug::parse("daily").unwrap(),
            prior_slugs: Vec::new(),
            kind: TodoKind::Task,
            status: TodoStatus::Active,
            created: ts,
            created_by: crate::evidence::Actor::Person { name: "dev".into() },
            human_involved: None,
            revision: 1,
            group: None,
            after: Vec::new(),
            schedule: None,
            catch_up: CatchUp::Once,
            claim: None,
            branch: None,
            bindings,
            hold: None,
            hold_history: Vec::new(),
            label_actions: Vec::new(),
            artifacts: vec![Artifact {
                name: crate::evidence::ArtifactName::new(artifact_names::TASK_PLAN),
                address: None,
                versions: vec![Version {
                    digest: digest("plan"),
                    writer,
                    created: ts,
                    content: Some("do it".into()),
                    derived_from: Vec::new(),
                    grounding: Default::default(),
                    remote: None,
                    sequence: 2,
                }],
            }],
            stamps: Vec::new(),
            delivery: None,
            removal: None,
            sequence: 2,
        };

        // Direct session writer with no binding resolves directly and timing() is Some even without schedule.
        let direct = make_task(
            crate::evidence::Actor::Session(prep_sess.clone()),
            Vec::new(),
        );
        let t = timing(&direct, Some(&t3)).expect("unscheduled task must return TaskTiming");
        assert!(t.schedule.is_none());
        assert_eq!(
            t.preparer,
            TaskPreparerStatus::Resolved {
                session: prep_sess.clone(),
                role: None,
            }
        );

        // Matching released child resolves with its role.
        let child_binding = Binding {
            role: RoleName::parse("task-preparer").unwrap(),
            session: Some(prep_sess.clone()),
            worktree: None,
            attempt: Attempt {
                runtime: Some(t3.clone()),
                assignment: AssignmentKind::Child,
                number: 1,
                semantic_key: "instrukt:todo:demo/id:task-preparer:1".into(),
                completion_sequence: Some(3),
                released_at: Some(ts),
                ..Default::default()
            },
        };
        let delegated = make_task(
            crate::evidence::Actor::Session(prep_sess.clone()),
            vec![child_binding.clone()],
        );
        assert_eq!(
            resolve_task_preparer(&delegated, Some(&t3)),
            TaskPreparerStatus::Resolved {
                session: prep_sess.clone(),
                role: Some(RoleName::parse("task-preparer").unwrap()),
            }
        );

        // Prefix-divergent binding vs writer within same runtime is Conflicting (never normalized).
        let mut conflicting_binding = child_binding.clone();
        conflicting_binding.session = Some(prefixed_sess);
        let conflicted = make_task(
            crate::evidence::Actor::Session(prep_sess.clone()),
            vec![conflicting_binding],
        );
        assert!(matches!(
            resolve_task_preparer(&conflicted, Some(&t3)),
            TaskPreparerStatus::Conflicting { .. }
        ));

        // Open child attempt is StillOpen.
        let mut open_binding = child_binding;
        open_binding.attempt.released_at = None;
        open_binding.attempt.completion_sequence = None;
        let open = make_task(
            crate::evidence::Actor::Session(prep_sess),
            vec![open_binding],
        );
        assert!(matches!(
            resolve_task_preparer(&open, Some(&t3)),
            TaskPreparerStatus::StillOpen { .. }
        ));

        // Wrong runtime is WrongRuntime.
        let wrong_rt = make_task(crate::evidence::Actor::Session(other_rt), Vec::new());
        assert!(matches!(
            resolve_task_preparer(&wrong_rt, Some(&t3)),
            TaskPreparerStatus::WrongRuntime { .. }
        ));

        // Non-session writer is Missing (never falls back to creator).
        let non_session = make_task(
            crate::evidence::Actor::Person { name: "dev".into() },
            Vec::new(),
        );
        assert!(matches!(
            resolve_task_preparer(&non_session, Some(&t3)),
            TaskPreparerStatus::Missing { .. }
        ));
    }
}
