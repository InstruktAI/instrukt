//! Which of the developer's computers keeps a project's todos
//! (`project/instrukt/spec/feature/runner/build-computers`, "Taking part").
//!
//! Every computer that is no build computer keeps its own. A build computer
//! asks the others once and remembers what it learned, so a computer that
//! cannot be reached never leads to a second list.

use instrukt_core::config::{Configuration, Module, module_enabled};
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::{self, MachineId};
use instrukt_core::publication::PublishedRecord;
use instrukt_core::state_db::rusqlite::{OptionalExtension as _, params};
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use instrukt_runner::build_computers;
use instrukt_runner::interfaces::{ListPresence, ListStanding};

use super::_error::WorkError;
use super::Work;

/// Where a project's todos are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Keeper {
    Here,
    At(MachineId),
}

type Answers = [(MachineId, Option<ListStanding>)];

/// Who keeps the list, judged by what the other computers answered and
/// whether this build computer has todos of the project, `own`. Silence says
/// nothing: without an answer from a computer that keeps lists for the
/// others, none is started here.
fn judge(project: &ProjectSlug, answers: &Answers, own: bool) -> Result<Keeper, WorkError> {
    let having = |serves: bool, has: ListPresence| {
        let answered = answers.iter().filter_map(move |(computer, said)| {
            let said = said.as_ref()?;
            (said.serves == serves && said.has == has).then_some((computer, said))
        });
        answered.collect::<Vec<_>>()
    };
    let one = |homes: &[(&MachineId, &ListStanding)]| match homes {
        [] => Ok(None),
        [(computer, _)] => Ok(Some(Keeper::At((*computer).clone()))),
        several => Err(WorkError::refused(format!(
            "{} each keep todos of `{project}`; there is no telling which list is meant",
            named(several)
        ))),
    };
    if let Some(home) = one(&having(true, ListPresence::Todos))? {
        return Ok(home);
    }
    if !answers
        .iter()
        .any(|(_, said)| said.as_ref().is_some_and(|said| said.serves))
    {
        return Err(unreachable(project));
    }
    if own {
        return Ok(Keeper::Here);
    }
    let elsewhere = having(false, ListPresence::Todos);
    if !elsewhere.is_empty() {
        return Err(kept_only_at(project, &elsewhere));
    }
    Ok(one(&having(true, ListPresence::Project))?.unwrap_or(Keeper::Here))
}

fn unreachable(project: &ProjectSlug) -> WorkError {
    WorkError::refused(format!(
        "your home computer cannot be reached, so it is not known where the todos of `{project}` are kept; nothing was recorded"
    ))
}

fn kept_only_at(project: &ProjectSlug, computers: &[(&MachineId, &ListStanding)]) -> WorkError {
    WorkError::refused(format!(
        "the todos of `{project}` are kept on {}, where the project was started; use them there",
        named(computers)
    ))
}

fn named(computers: &[(&MachineId, &ListStanding)]) -> String {
    let names: Vec<&str> = computers
        .iter()
        .map(|(computer, said)| said.name.as_deref().unwrap_or(computer.as_str()))
        .collect();
    names.join(" and ")
}

impl Work {
    /// Where `project`'s todos are kept, asking the other computers when
    /// this one is a build computer and does not know yet. A command that
    /// arrived from elsewhere is always about this record.
    pub(super) fn keeper(&self, project: &ProjectSlug) -> Result<Keeper, WorkError> {
        if self.remote().is_some() || !self.is_build_computer()? {
            return Ok(Keeper::Here);
        }
        if let Some(known) = self.known_keeper(project)? {
            return Ok(known);
        }
        let answers = build_computers::lists(self.home(), self.now(), project)
            .inspect_err(|error| tracing::warn!(event = "list_keeper_unasked", %project, %error))
            .map_err(|_| unreachable(project))?;
        let keeper = judge(project, &answers, self.has_todos(project)?)?;
        self.keep_keeper(project, &keeper)?;
        Ok(keeper)
    }

    /// Refuses the first todo of `project` on a home computer while a build
    /// computer that answers keeps the project's list.
    pub(super) fn admit_first_todo(&self, project: &ProjectSlug) -> Result<(), WorkError> {
        if self.is_build_computer()? || self.has_todos(project)? {
            return Ok(());
        }
        // Without other computers to ask, this one starts the list.
        let answers = build_computers::lists(self.home(), self.now(), project).unwrap_or_default();
        let keeping: Vec<(&MachineId, &ListStanding)> = answers
            .iter()
            .filter_map(|(computer, said)| Some((computer, said.as_ref()?)))
            .filter(|(_, said)| !said.serves && said.has == ListPresence::Todos)
            .collect();
        if keeping.is_empty() {
            return Ok(());
        }
        Err(kept_only_at(project, &keeping))
    }

    /// What this computer has of `project`'s todos, for another one that
    /// asks.
    pub(super) fn list_presence(&self, project: &ProjectSlug) -> Result<ListPresence, WorkError> {
        if matches!(self.known_keeper(project)?, Some(Keeper::At(_))) {
            return Ok(ListPresence::Nothing);
        }
        if self.has_todos(project)? {
            return Ok(ListPresence::Todos);
        }
        let published = PublishedRecord::load(self.home(), project)
            .map_err(|error| WorkError::refused(error.to_string()))?;
        let tracked = match &published {
            Some(record) => module_enabled(self.home(), Some(&record.checkout), Module::Todos)?,
            None => false,
        };
        Ok(if tracked {
            ListPresence::Project
        } else {
            ListPresence::Nothing
        })
    }

    pub(super) fn is_build_computer(&self) -> Result<bool, WorkError> {
        Ok(Configuration::load_global(self.home())?.runner_build_computer()?)
    }

    /// Whether any todo of `project` was ever recorded here, retained ones
    /// included.
    fn has_todos(&self, project: &ProjectSlug) -> Result<bool, WorkError> {
        let Some(db) = StateRead::open(self.home())? else {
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

    fn known_keeper(&self, project: &ProjectSlug) -> Result<Option<Keeper>, WorkError> {
        let Some(db) = StateRead::open(self.home())? else {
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
        let computer = MachineId::parse(&stored).ok_or_else(|| {
            WorkError::refused(format!(
                "the computer that keeps the todos of `{project}` is recorded unreadably"
            ))
        })?;
        Ok(Some(if computer == machine::machine_id(self.home())? {
            Keeper::Here
        } else {
            Keeper::At(computer)
        }))
    }

    fn keep_keeper(&self, project: &ProjectSlug, keeper: &Keeper) -> Result<(), WorkError> {
        let computer = match keeper {
            Keeper::Here => machine::machine_id(self.home())?,
            Keeper::At(computer) => computer.clone(),
        };
        let mut db = StateDb::open(self.home())?;
        let path = db.path().to_path_buf();
        db.write(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO todo_list_keepers (project, computer) VALUES (?1, ?2)",
                params![project.as_str(), computer.as_str()],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok::<_, WorkError>(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "aaaaaaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbbbbbbbbbb";

    fn said(computer: &str, serves: bool, has: ListPresence) -> (MachineId, Option<ListStanding>) {
        let standing = ListStanding {
            name: Some(format!("the {}", if serves { "mini" } else { "laptop" })),
            serves,
            has,
        };
        (MachineId::parse(computer).unwrap(), Some(standing))
    }

    fn at(answers: &Answers, own: bool) -> Result<Keeper, String> {
        judge(&ProjectSlug::parse("demo").unwrap(), answers, own).map_err(|error| error.to_string())
    }

    #[test]
    fn the_home_computers_todos_come_before_older_ones_here() {
        let home = said(HOME, true, ListPresence::Todos);
        let silent = (MachineId::parse(OTHER).unwrap(), None);
        let keeper = Keeper::At(MachineId::parse(HOME).unwrap());
        assert_eq!(at(&[silent, home], true), Ok(keeper));
    }

    #[test]
    fn a_project_only_this_computer_has_todos_of_stays_here() {
        assert_eq!(
            at(&[said(HOME, true, ListPresence::Project)], true),
            Ok(Keeper::Here)
        );
        assert_eq!(
            at(&[said(HOME, true, ListPresence::Nothing)], false),
            Ok(Keeper::Here)
        );
    }

    #[test]
    fn a_new_project_both_have_is_kept_at_home() {
        let keeper = Keeper::At(MachineId::parse(HOME).unwrap());
        assert_eq!(
            at(&[said(HOME, true, ListPresence::Project)], false),
            Ok(keeper)
        );
    }

    #[test]
    fn no_list_starts_while_no_home_computer_answers() {
        let silent = (MachineId::parse(HOME).unwrap(), None);
        let laptop = said(OTHER, false, ListPresence::Nothing);
        insta::assert_snapshot!(at(&[silent, laptop], false).unwrap_err(), @"your home computer cannot be reached, so it is not known where the todos of `demo` are kept; nothing was recorded");
    }

    #[test]
    fn a_list_of_another_build_computer_is_named_and_not_doubled() {
        let home = said(HOME, true, ListPresence::Project);
        let laptop = said(OTHER, false, ListPresence::Todos);
        insta::assert_snapshot!(at(&[home, laptop], false).unwrap_err(), @"the todos of `demo` are kept on the laptop, where the project was started; use them there");
    }

    #[test]
    fn two_home_computers_with_todos_leave_it_undecided() {
        let answers = [
            said(HOME, true, ListPresence::Todos),
            said(OTHER, true, ListPresence::Todos),
        ];
        insta::assert_snapshot!(at(&answers, false).unwrap_err(), @"the mini and the mini each keep todos of `demo`; there is no telling which list is meant");
    }
}
