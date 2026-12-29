//! Which of the developer's computers keeps a project's todos, as this one
//! knows it (`project/instrukt/spec/feature/runner/build-computers`, "Taking
//! part"). Only a build computer has to know: every other one keeps its own.
//! Work finds the keeper out and writes it; configuration, installation and
//! the runner read here whether a project's list is theirs to serve.

use rusqlite::{OptionalExtension as _, params};

use crate::config::{ConfigError, Configuration, Module};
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

/// Whether this computer leaves `project`, as `config` has it, to the one that
/// keeps its todos: handing them out, integration and automatic review. So it
/// does while it is not known yet which one that is. A project without todos
/// has no keeper to leave anything to.
pub fn left_to_keeper(
    home: &Home,
    config: &Configuration,
    project: &ProjectSlug,
) -> Result<bool, TodoListError> {
    Ok(config.module_enabled(Module::Todos)?
        && !served_here(home, config.runner_build_computer()?, project)?)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};

    const OTHER: &str = "bbbbbbbbbbbbbbbb";

    /// Whether a computer leaves the project `demo` to its keeper.
    fn leaves(build_computer: bool, todos: bool, keeper: Option<&Keeper>) -> bool {
        let dir = crate::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root = dir.path().join("demo");
        crate::fsx::create_dir_all(home.root()).unwrap();
        crate::fsx::create_dir_all(&root).unwrap();
        let global = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{build_computer: {build_computer}}}\n"
        );
        crate::fsx::write(home.global_config(), global).unwrap();
        let project = format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: {todos}}}\n"
        );
        crate::fsx::write(root.join("instrukt.yaml"), project).unwrap();
        let demo = ProjectSlug::parse("demo").unwrap();
        if let Some(keeper) = keeper {
            remember(&home, &demo, keeper).unwrap();
        }
        let config = Configuration::load(&home, Some(&root)).unwrap();
        left_to_keeper(&home, &config, &demo).unwrap()
    }

    #[test]
    fn a_build_computer_leaves_a_project_to_its_keeper_until_that_is_itself() {
        let other = Keeper::At(MachineId::parse(OTHER).unwrap());
        assert!(leaves(true, true, Some(&other)));
        assert!(leaves(true, true, None));
        assert!(!leaves(true, true, Some(&Keeper::Here)));
    }

    #[test]
    fn a_project_without_todos_and_any_other_computer_leave_nothing() {
        assert!(!leaves(true, false, None));
        assert!(!leaves(false, true, None));
    }
}
