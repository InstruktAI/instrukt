//! Which of the developer's computers keeps a project's todos, as this one
//! knows it (`project/instrukt/spec/feature/runner/build-computers`, "Taking
//! part"). Only a build computer has to know: every other one keeps its own.
//! Work finds the keeper out and writes it; configuration, installation and
//! the runner read here whether a project's list is theirs to serve.

use rusqlite::{OptionalExtension as _, params};

use crate::config::ConfigError;
use crate::home::Home;
use crate::ids::ProjectSlug;
use crate::machine::{self, MachineError, MachineId};
use crate::state_db::rusqlite;
use crate::state_db::{StateDb, StateDbError, StateRead};

#[derive(Debug, thiserror::Error)]
pub enum TodoListError {
    #[error(transparent)]
    State(#[from] StateDbError),
    #[error(transparent)]
    Machine(#[from] MachineError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("the computer that keeps the todos of `{0}` is recorded unreadably")]
    Unreadable(ProjectSlug),
}

/// Where a project's todos are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keeper {
    Here,
    At(MachineId),
}

/// The keeper of `project`'s list, once it was found out.
pub fn known(home: &Home, project: &ProjectSlug) -> Result<Option<Keeper>, TodoListError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(None);
    };
    let stored: Option<String> = db
        .conn()
        .query_row(
            "SELECT computer FROM todo_list_keepers WHERE project = ?1",
            params![project.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(db.path()))?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let computer =
        MachineId::parse(&stored).ok_or_else(|| TodoListError::Unreadable(project.clone()))?;
    Ok(Some(if computer == machine::machine_id(home)? {
        Keeper::Here
    } else {
        Keeper::At(computer)
    }))
}

/// Remembers the keeper of `project`'s list. The first one stays.
pub fn remember(home: &Home, project: &ProjectSlug, keeper: &Keeper) -> Result<(), TodoListError> {
    let computer = match keeper {
        Keeper::Here => machine::machine_id(home)?,
        Keeper::At(computer) => computer.clone(),
    };
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write(|tx| {
        tx.execute(
            "INSERT OR IGNORE INTO todo_list_keepers (project, computer) VALUES (?1, ?2)",
            params![project.as_str(), computer.as_str()],
        )
        .map_err(StateDbError::sqlite(&path))?;
        Ok::<_, TodoListError>(())
    })
}

/// Whether any todo of `project` was ever recorded here, retained ones
/// included.
pub fn has_todos(home: &Home, project: &ProjectSlug) -> Result<bool, TodoListError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(false);
    };
    Ok(db
        .conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM todos WHERE project = ?1)",
            params![project.as_str()],
            |row| row.get(0),
        )
        .map_err(StateDbError::sqlite(db.path()))?)
}

/// Whether this computer has `project`'s list to serve: always, unless it is
/// a build computer that knows another keeper, or knows none and has no todo
/// of it.
pub fn served_here(
    home: &Home,
    build_computer: bool,
    project: &ProjectSlug,
) -> Result<bool, TodoListError> {
    if !build_computer {
        return Ok(true);
    }
    Ok(match known(home, project)? {
        Some(keeper) => keeper == Keeper::Here,
        None => has_todos(home, project)?,
    })
}

/// Whether another computer is known to keep `project`'s list, so that what
/// goes with it, integration and review included, is that computer's.
pub fn kept_elsewhere(
    home: &Home,
    build_computer: bool,
    project: &ProjectSlug,
) -> Result<bool, TodoListError> {
    Ok(build_computer && matches!(known(home, project)?, Some(Keeper::At(_))))
}

/// The open todos this computer still holds of projects whose list another
/// one keeps: each project with their names.
pub fn left_behind(home: &Home) -> Result<Vec<(String, Vec<String>)>, TodoListError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(Vec::new());
    };
    let sql = StateDbError::sqlite(db.path());
    let mut read = db
        .conn()
        .prepare(
            "SELECT t.project, group_concat(t.slug, char(10)) FROM todos AS t
             JOIN todo_list_keepers AS k ON k.project = t.project AND k.computer <> ?1
             WHERE t.status IN ('active', 'iceboxed', 'structural_holder')
             GROUP BY t.project ORDER BY t.project",
        )
        .map_err(&sql)?;
    let me = machine::machine_id(home)?;
    let rows = read
        .query_map(params![me.as_str()], |row| {
            let slugs: String = row.get(1)?;
            Ok((row.get(0)?, slugs.lines().map(str::to_owned).collect()))
        })
        .map_err(&sql)?
        .collect::<Result<_, _>>()
        .map_err(&sql)?;
    Ok(rows)
}
