//! Where a todo's sessions run when that is not this computer, and the
//! authority of a command that arrives from there
//! (`project/instrukt/spec/feature/work/todos`, "One list for all of a
//! developer's computers").
//!
//! The record stays here. A placement names the one other computer whose
//! sessions may act on the todo, with a generation that rises each time the
//! todo is placed or taken back. A command carries the generation it was
//! issued under, so one from before a change is refused however late it
//! arrives. An applied command's identity is written in the transaction of
//! its change, so a repeat after a lost answer is recognised.

use std::path::Path;
use std::sync::Arc;

use instrukt_core::config::{AgentSelection, Configuration};
use instrukt_core::ids::{SessionRef, TodoSlug};
use instrukt_core::machine::MachineId;
use instrukt_core::state_db::rusqlite::{self, Connection, OptionalExtension, Transaction, params};
use instrukt_core::state_db::{StateDbError, StateRead};
use instrukt_runner::build_computers::Assigning;
use instrukt_runner::interfaces::{
    AssignmentKind, ChosenComputer, Continuation, HostedTodo, PlacementStanding, Placements,
    ProjectRef, TodoKind, TodoPlacement, WorkInterfaceError, WorkflowAssignments as _,
};

use instrukt_runner::runtime::WorktreeRequest;

use jiff::Timestamp;

use super::_error::WorkError;
use super::_model::TodoId;
use super::_remote::RemoteOperation;
use super::_session::Session;
use super::_store::Store;
use super::{Checkout, Work};
use crate::workflow::Workflow;

/// The computer a todo's sessions run on, other than this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub todo: TodoId,
    pub computer: MachineId,
    /// Its name in the runtime.
    pub name: Option<String>,
    /// A person chose it.
    pub chosen: bool,
    pub at: Timestamp,
    pub generation: u32,
}

/// A command issued by a session on the computer a todo is placed on. The
/// transport vouches for `computer`; everything else is that computer's word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCommand {
    pub computer: MachineId,
    /// The stay of the todo it was given under; `None` for a command on the
    /// project's list.
    pub stay: Option<Stay>,
    /// The sender is one of the developer's build computers, which may use
    /// the whole list.
    pub build_computer: bool,
    /// Names this command, the same each time it is sent.
    pub operation: String,
    /// The digest of what the command asks, so one name never covers two
    /// different commands.
    pub request: String,
    /// `None` for a person's own command.
    pub session: Option<SessionRef>,
    /// The session's checkout there, for a command that reads it.
    pub checkout: Option<Checkout>,
    /// What a worker it reserves runs on there. Its accounts are that
    /// computer's, so it chose this itself.
    pub selection: Option<AgentSelection>,
}

/// One stay of a todo on another computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stay {
    pub todo: TodoId,
    pub generation: u32,
}

/// How a remote command stands against the record.
#[derive(Debug, PartialEq, Eq)]
enum Standing {
    New,
    /// Applied before, leaving the todo at this revision.
    Applied(u64),
}

/// One answer for every command outside its placement: it tells the sender
/// nothing about what this record holds.
pub(super) fn outside() -> WorkError {
    WorkError::refused("this todo does not run on the computer the command came from")
}

fn continued() -> WorkError {
    WorkError::refused(
        "this todo was continued elsewhere while its computer was away; nothing was recorded",
    )
}

/// Judges `command`, on the todo `todo` or on the list as a whole, against
/// the placements and the applied commands `conn` shows.
fn standing(
    conn: &Connection,
    path: &Path,
    command: &RemoteCommand,
    todo: Option<&TodoId>,
) -> Result<Standing, WorkError> {
    match (&command.stay, todo) {
        (Some(stay), Some(todo)) if stay.todo == *todo => admit_stay(conn, path, command, stay)?,
        (None, todo) if command.build_computer => {
            if let Some(todo) = todo {
                admit_to_list(conn, path, command, todo)?;
            }
        }
        _ => return Err(outside()),
    }
    let applied: Option<(String, u64)> = conn
        .query_row(
            "SELECT request, revision FROM todo_remote_commands WHERE operation = ?1",
            params![command.operation],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?;
    match applied {
        None => Ok(Standing::New),
        Some((request, revision)) if request == command.request => Ok(Standing::Applied(revision)),
        Some(_) => Err(WorkError::refused(
            "this command's name already belongs to a different command; nothing was recorded",
        )),
    }
}

fn placed(
    conn: &Connection,
    path: &Path,
    todo: &TodoId,
) -> Result<Option<(Option<String>, u32)>, WorkError> {
    Ok(conn
        .query_row(
            "SELECT computer, generation FROM todo_placements WHERE todo_id = ?1",
            params![todo.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?)
}

/// Admits a command on the project's list to `todo`, unless its session
/// worked on that todo during a stay that ended: it does not know what
/// happened since.
fn admit_to_list(
    conn: &Connection,
    path: &Path,
    command: &RemoteCommand,
    todo: &TodoId,
) -> Result<(), WorkError> {
    let there = placed(conn, path, todo)?.and_then(|(computer, _)| computer);
    if there.as_deref() != Some(command.computer.as_str()) && worked_on(conn, path, command, todo)?
    {
        return Err(continued());
    }
    Ok(())
}

/// Whether the stay `command` names is over while its session never worked on
/// the todo.
pub(super) fn past_its_stay(
    conn: &Connection,
    path: &Path,
    command: &RemoteCommand,
) -> Result<bool, WorkError> {
    let Some(stay) = &command.stay else {
        return Ok(false);
    };
    let lasting = placed(conn, path, &stay.todo)?.is_some_and(|(computer, generation)| {
        computer.as_deref() == Some(command.computer.as_str()) && generation == stay.generation
    });
    Ok(!lasting && !worked_on(conn, path, command, &stay.todo)?)
}

/// Whether the session of `command` ever held an assignment on `todo`, also
/// one that a later session took over.
fn worked_on(
    conn: &Connection,
    path: &Path,
    command: &RemoteCommand,
    todo: &TodoId,
) -> Result<bool, WorkError> {
    let Some(session) = &command.session else {
        return Ok(false);
    };
    let held = super::_assignment::assignment_candidates(conn, path, session, &[])?;
    Ok(held.iter().any(|held| held.is_on(todo.as_str())))
}

/// Admits a command given under `stay` while that stay lasts.
fn admit_stay(
    conn: &Connection,
    path: &Path,
    command: &RemoteCommand,
    stay: &Stay,
) -> Result<(), WorkError> {
    let Some((computer, generation)) = placed(conn, path, &stay.todo)? else {
        return Err(outside());
    };
    if generation != stay.generation {
        // Only a computer that names a generation it held learns that the
        // todo moved on; any other sender gets the uniform refusal.
        let held = conn
            .query_row(
                "SELECT 1 FROM todo_placement_history
                 WHERE todo_id = ?1 AND generation = ?2 AND computer = ?3",
                params![
                    stay.todo.as_str(),
                    stay.generation,
                    command.computer.as_str()
                ],
                |_| Ok(()),
            )
            .optional()
            .map_err(StateDbError::sqlite(path))?;
        return Err(if held.is_some() {
            continued()
        } else {
            outside()
        });
    }
    if computer.as_deref() != Some(command.computer.as_str()) {
        return Err(outside());
    }
    Ok(())
}

/// Admits `command` to the todo it entered, `entered`, before its operation
/// reads the record, or without one to the list. To a command that may not
/// use the list, a todo that does not exist here is refused as one that runs
/// elsewhere is.
pub(super) fn admit(
    store: &Store,
    command: &RemoteCommand,
    entered: Option<&TodoId>,
) -> Result<(), WorkError> {
    let standing = store.read(Err(()), |conn, path, _| {
        Ok(Ok(standing(conn, path, command, entered)?))
    })?;
    match standing {
        // No todo was ever recorded here.
        Err(()) if command.build_computer && command.stay.is_none() => Ok(()),
        Err(()) => Err(outside()),
        Ok(Standing::New) => Ok(()),
        Ok(Standing::Applied(revision)) => Err(WorkError::AlreadyApplied { revision }),
    }
}

/// The todo the command named `operation` changed when it was applied.
pub(super) fn applied_to(store: &Store, operation: &str) -> Result<Option<TodoId>, WorkError> {
    store.read(None, |conn, path, _| {
        let todo: Option<String> = conn
            .query_row(
                "SELECT todo_id FROM todo_remote_commands WHERE operation = ?1",
                params![operation],
                |row| row.get(0),
            )
            .optional()
            .map_err(StateDbError::sqlite(path))?;
        Ok(todo.as_deref().and_then(TodoId::parse))
    })
}

/// Runs `act` while `command`'s stay lasts and cannot end.
pub(super) fn while_placed<T>(
    store: &Store,
    command: &RemoteCommand,
    act: impl FnOnce() -> Result<T, WorkError>,
) -> Result<T, WorkError> {
    store.write(|tx, path, _| {
        standing(
            tx,
            path,
            command,
            command.stay.as_ref().map(|stay| &stay.todo),
        )?;
        act()
    })
}

/// Admits `command` again inside the transaction of its change, which writes
/// `changed`, and records it as applied there, unless the change is what a
/// refusal leaves behind (`refusing`). A command given under a stay changes
/// its own todo and no other. One on the list acts on `target`, with the
/// related todos its operation writes.
pub(super) fn apply(
    tx: &Transaction<'_>,
    path: &Path,
    command: &RemoteCommand,
    target: Option<&TodoId>,
    changed: &[(&TodoId, u64)],
    refusing: bool,
) -> Result<(), WorkError> {
    let (todo, revision) = match changed {
        [] => return Ok(()),
        [(todo, revision)] => (*todo, *revision),
        several => *several
            .iter()
            .find(|(todo, _)| command.stay.is_none() && Some(*todo) == target)
            .ok_or_else(outside)?,
    };
    if let Standing::Applied(revision) = standing(tx, path, command, Some(todo))? {
        return Err(WorkError::AlreadyApplied { revision });
    }
    if refusing {
        return Ok(());
    }
    // The todo a command creates is written later in this transaction.
    tx.execute_batch("PRAGMA defer_foreign_keys = ON")
        .map_err(StateDbError::sqlite(path))?;
    tx.execute(
        "INSERT INTO todo_remote_commands (todo_id, operation, request, revision)
         VALUES (?1, ?2, ?3, ?4)",
        params![todo.as_str(), command.operation, command.request, revision],
    )
    .map_err(StateDbError::sqlite(path))?;
    Ok(())
}

impl Work {
    /// This record as `command`'s session acts on it, from the computer its
    /// todo is placed on.
    pub fn for_remote(mut self, command: RemoteCommand) -> Self {
        self.remote = Some(command);
        self
    }

    /// The other computer `slug` runs on, if it runs on one.
    pub fn placement(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
    ) -> Result<Option<Placement>, WorkError> {
        let mut s = Session::open_read(self, project)?;
        let index = s.enter(slug)?;
        let todo = s.items[index].record.id.clone();
        Ok(self
            .placement_row(&todo)?
            .and_then(|row| row.placement(&todo)))
    }

    /// Every todo that runs on another computer, with that computer.
    pub fn placements(&self) -> Result<Vec<Placement>, WorkError> {
        let Some(db) = StateRead::open(self.home())? else {
            return Ok(Vec::new());
        };
        let sql = StateDbError::sqlite(db.path());
        let mut statement = db
            .conn()
            .prepare(&format!("SELECT {ROW}, todo_id FROM todo_placements"))
            .map_err(&sql)?;
        let rows = statement
            .query_map([], |row| Ok((Row::read(row)?, row.get::<_, String>(5)?)))
            .map_err(&sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(&sql)?;
        Ok(rows
            .into_iter()
            .filter_map(|(row, todo)| row.placement(&TodoId::parse(&todo)?))
            .collect())
    }

    fn placement_row(&self, todo: &TodoId) -> Result<Option<Row>, WorkError> {
        let Some(db) = StateRead::open(self.home())? else {
            return Ok(None);
        };
        Ok(db
            .conn()
            .query_row(
                &format!("SELECT {ROW} FROM todo_placements WHERE todo_id = ?1"),
                params![todo.as_str()],
                Row::read,
            )
            .optional()
            .map_err(StateDbError::sqlite(db.path()))?)
    }

    /// Places `slug` on `computer`, or with `None` takes it back to this one.
    /// Every command issued under an earlier placement is refused from here
    /// on. Returns the new generation.
    pub fn place(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        computer: Option<&MachineId>,
    ) -> Result<u32, WorkError> {
        self.place_as(project, slug, computer, None, false)
    }

    fn place_as(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        computer: Option<&MachineId>,
        name: Option<&str>,
        chosen: bool,
    ) -> Result<u32, WorkError> {
        if self.remote.is_some() {
            return Err(outside());
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(slug)?;
        let todo = s.items[index].record.id.clone();
        let computer = computer.map(MachineId::as_str);
        let now = s.now;
        s.store.write(|tx, path, _| {
            let generation: u32 = tx
                .query_row(
                    "INSERT INTO todo_placements (todo_id, computer, name, chosen, at, generation)
                     VALUES (?1, ?2, ?3, ?4, ?5, 1)
                     ON CONFLICT (todo_id) DO UPDATE
                     SET computer = excluded.computer, name = excluded.name,
                         chosen = excluded.chosen, at = excluded.at,
                         generation = generation + 1
                     RETURNING generation",
                    params![todo.as_str(), computer, name, chosen, now.to_string()],
                    |row| row.get(0),
                )
                .map_err(StateDbError::sqlite(path))?;
            if let Some(computer) = computer {
                tx.execute(
                    "INSERT INTO todo_placement_history (todo_id, generation, computer)
                     VALUES (?1, ?2, ?3)",
                    params![todo.as_str(), generation, computer],
                )
                .map_err(StateDbError::sqlite(path))?;
            }
            Ok(generation)
        })
    }
}

/// Where a person has a todo run next.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChosenPlace {
    /// The other computer's name; `None` for the one that records the todo.
    pub computer: Option<String>,
    /// What speaks against it.
    pub caution: Option<String>,
}

impl Work {
    /// This record as this computer itself uses it, and no command from
    /// elsewhere.
    pub(super) fn as_itself(&self) -> Self {
        Self {
            remote: None,
            github: self.github_access(),
            screening_gate: self.screening_gate.clone(),
            home: self.home().clone(),
            env: self.env().clone(),
            clock: self.clock.clone(),
            runtimes: self.runtimes().clone(),
        }
    }

    /// Has `todo` run on the computer `named`, or with `home` on the one that
    /// records it, as a person chose.
    pub fn run_on(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        named: &str,
    ) -> Result<ChosenPlace, WorkError> {
        if let Some(home) = self.elsewhere(project, todo)? {
            return home.read(RemoteOperation::RunOn {
                computer: named.into(),
            });
        }
        // Who asks is admitted to the todo; the choice itself is home's act.
        Session::open_read(self, project)?.enter(todo)?;
        let here = Arc::new(self.as_itself());
        let refused = |error: String| WorkError::refused(error);
        let config = Configuration::load(self.home(), Some(&project.root))?;
        let adapter = self
            .runtimes()
            .adapter(config.runner_runtime()?.name(), self.env())
            .map_err(|error| refused(error.to_string()))?;
        let role = Workflow::new(self.home().clone(), here.clone(), self.env().clone())
            .assignment(project, todo)
            .map_err(|error| refused(error.to_string()))?
            .and_then(|assignment| assignment.orchestrator)
            .ok_or_else(|| refused(format!("`{todo}` has no work to start now")))?;
        let assigning = Assigning {
            home: self.home(),
            adapter: adapter.as_ref(),
            placements: here.as_ref(),
            project,
            todo,
            role: &role,
            now: self.now(),
        };
        if named.eq_ignore_ascii_case("home") {
            assigning
                .here()
                .map_err(|error| refused(error.to_string()))?;
            return Ok(ChosenPlace {
                computer: None,
                caution: None,
            });
        }
        let (computer, caution) = assigning
            .on(named)
            .map_err(|error| refused(error.to_string()))?;
        Ok(ChosenPlace {
            computer: Some(computer),
            caution,
        })
    }
}

/// The columns [`Row::read`] takes, in its order.
const ROW: &str = "computer, name, chosen, at, generation";

/// A todo's row as stored: without a computer it is back on this one.
struct Row {
    computer: Option<String>,
    name: Option<String>,
    chosen: bool,
    at: String,
    generation: u32,
}

impl Row {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            computer: row.get(0)?,
            name: row.get(1)?,
            chosen: row.get(2)?,
            at: row.get(3)?,
            generation: row.get(4)?,
        })
    }

    fn placement(self, todo: &TodoId) -> Option<Placement> {
        Some(Placement {
            todo: todo.clone(),
            computer: MachineId::parse(&self.computer?)?,
            name: self.name,
            chosen: self.chosen,
            at: self.at.parse().ok()?,
            generation: self.generation,
        })
    }
}

impl Work {
    /// How often `todo` changed computers so far.
    fn generation(&self, todo: &TodoId) -> Result<u32, WorkError> {
        Ok(self.placement_row(todo)?.map_or(0, |row| row.generation))
    }
}

/// The name of the computer `todo` runs on, when `placed` holds it.
pub(super) fn runs_on(placed: &[Placement], todo: &TodoId) -> Option<String> {
    let placed = placed.iter().find(|placed| placed.todo == *todo)?;
    let name = placed.name.clone();
    Some(name.unwrap_or_else(|| placed.computer.to_string()))
}

impl From<Placement> for TodoPlacement {
    fn from(placement: Placement) -> Self {
        Self {
            todo: placement.todo.to_string(),
            computer: placement.computer,
            chosen: placement.chosen,
            at: placement.at,
            generation: placement.generation,
        }
    }
}

impl Placements for Work {
    fn placement(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
    ) -> Result<Option<TodoPlacement>, WorkInterfaceError> {
        Ok(Self::placement(self, project, todo)?.map(Into::into))
    }

    fn standing(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
    ) -> Result<PlacementStanding, WorkInterfaceError> {
        let mut s = Session::open_read(self, project)?;
        let index = s.enter(todo)?;
        let record = &s.items[index].record;
        let row = self.placement_row(&record.id)?;
        let by_person = row.as_ref().is_some_and(|row| row.chosen);
        let placed = row.and_then(|row| row.placement(&record.id));
        let known =
            record.kind == TodoKind::Task || record.bindings.iter().any(|b| b.session.is_some());
        // Preparation can leave its branch here without a session on record.
        let branch = format!("refs/heads/{}/work", record.slug);
        let unstarted = !known
            && !instrukt_core::git::succeeds(
                &project.root,
                ["show-ref", "--verify", "--quiet", &branch],
            )
            .map_err(WorkError::from)?;
        Ok(PlacementStanding {
            placed: placed.map(Into::into),
            unstarted,
            by_person,
        })
    }

    fn place(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        on: &ChosenComputer,
    ) -> Result<TodoPlacement, WorkInterfaceError> {
        let name = on.name.as_deref();
        self.place_as(project, todo, Some(&on.computer), name, on.by_person)?;
        let placed = Self::placement(self, project, todo)?
            .ok_or_else(|| WorkError::refused("the placement was not kept"))?;
        Ok(placed.into())
    }

    fn choose_here(&self, project: &ProjectRef, todo: &TodoSlug) -> Result<(), WorkInterfaceError> {
        self.place_as(project, todo, None, None, true)?;
        Ok(())
    }

    fn take_back(&self, project: &ProjectRef, todo: &TodoSlug) -> Result<(), WorkInterfaceError> {
        Self::place(self, project, todo, None)?;
        Ok(())
    }

    fn continue_here(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        stopped: &SessionRef,
    ) -> Result<Continuation, WorkInterfaceError> {
        // The fence comes first: nothing from there may change what the
        // successor starts from.
        if Self::placement(self, project, todo)?.is_some() {
            Self::place(self, project, todo, None)?;
        }
        let mut s = Session::open(self, project)?;
        let index = s.enter(todo)?;
        let record = &s.items[index].record;
        let driver = record
            .bindings
            .iter()
            .position(|b| {
                // A start whose answer never came left no session on record.
                b.session.as_ref().is_none_or(|session| session == stopped)
                    && b.attempt.assignment == AssignmentKind::Driver
                    && b.attempt.released_at.is_none()
            })
            .ok_or_else(|| WorkError::refused("the stopped session holds no open assignment"))?;
        let key = record.bindings[driver].attempt.semantic_key.clone();
        let branch = record
            .branch
            .clone()
            .unwrap_or_else(|| format!("{}/work", record.slug));
        let id = record.id.clone();
        let open = |b: &super::Binding| {
            b.attempt.released_at.is_none() && b.attempt.assignment != AssignmentKind::Driver
        };
        let settled =
            record.bindings[driver].worktree.is_none() && !record.bindings.iter().any(open);
        if !settled {
            let now = s.now;
            s.commit("todo continued on its home computer", |s| {
                let bindings = &mut s.items[index].record.bindings;
                // That checkout is out of reach.
                bindings[driver].worktree = None;
                for worker in bindings.iter_mut().filter(|b| open(b)) {
                    worker.attempt.failure_reason =
                        Some("its computer went away; the todo went on without it".into());
                    worker.attempt.failed_at = Some(now);
                    worker.attempt.released_at = Some(now);
                }
                Ok(())
            })?;
        }
        let generation = self.generation(&id)?;
        let root = &project.root;
        let worktree = match super::_handover::release_branch(root, &id, generation, &branch)? {
            Some(head) => WorktreeRequest {
                from: head.to_string(),
                base: head.to_string(),
                branch,
            },
            None => {
                let (from, base) =
                    super::_attempts::phase_base_for_todo(self, &project.slug, &id, root, &branch)?;
                WorktreeRequest {
                    from,
                    base: base.to_string(),
                    branch,
                }
            }
        };
        Ok(Continuation { key, worktree })
    }

    fn host(&self, home: &MachineId, hosted: &HostedTodo) -> Result<(), WorkInterfaceError> {
        Ok(self.keep_hosted(home, hosted)?)
    }
}
