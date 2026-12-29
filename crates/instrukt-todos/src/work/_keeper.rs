//! Which of the developer's computers keeps a project's todos
//! (`project/instrukt/spec/feature/runner/build-computers`, "Taking part").
//!
//! Every computer that is no build computer keeps its own. A build computer
//! asks the others once and remembers what it learned, so a computer that
//! cannot be reached never leads to a second list.

use instrukt_core::config::{self, Configuration, Module, module_enabled};
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::MachineId;
use instrukt_core::publication::PublishedRecord;
use instrukt_core::todo_lists::{self, Keeper};
use instrukt_runner::build_computers;
use instrukt_runner::interfaces::{ListPresence, ListStanding, ProjectRef};

use super::_error::WorkError;
use super::Work;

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
        if let Some(known) = todo_lists::known(self.home(), project)? {
            return Ok(known);
        }
        let answers = build_computers::lists(self.home(), self.now(), project)
            .inspect_err(|error| tracing::warn!(event = "list_keeper_unasked", %project, %error))
            .map_err(|_| unreachable(project))?;
        let own = todo_lists::has_todos(self.home(), project)?;
        let keeper = judge(project, &answers, own)?;
        // Without a todo here nothing holds the list on this computer yet.
        if keeper != Keeper::Here || own {
            todo_lists::remember(self.home(), project, &keeper)?;
        }
        Ok(keeper)
    }

    /// Refuses a todo of `project` while this computer lacks what keeping its
    /// list takes, which for a build computer starts with the first todo.
    pub(super) fn admit_new_list(&self, project: &ProjectSlug) -> Result<(), WorkError> {
        if !self.is_build_computer()? || todo_lists::has_todos(self.home(), project)? {
            return Ok(());
        }
        match config::unmet_todos_screening(self.home())? {
            Some(reason) => Err(WorkError::TodosScreeningNotReady { reason }),
            None => Ok(()),
        }
    }

    /// Remembers that `project`'s list is on this build computer, once its
    /// first todo is.
    pub(super) fn keep_list_here(&self, project: &ProjectSlug) {
        let kept = self.is_build_computer().and_then(|build_computer| {
            if build_computer {
                todo_lists::remember(self.home(), project, &Keeper::Here)?;
            }
            Ok(())
        });
        if let Err(error) = kept {
            // The todo itself says so when the others are asked again.
            tracing::warn!(event = "list_keeper_unkept", %project, %error);
        }
    }

    /// `slug` as a project whose todos another computer keeps while this one
    /// does not have it.
    pub fn project_elsewhere(&self, slug: &ProjectSlug) -> Result<Option<ProjectRef>, WorkError> {
        if self.has_project(slug)? || self.keeper(slug)? == Keeper::Here {
            return Ok(None);
        }
        // It has no checkout here; the machine's own settings apply.
        Ok(Some(ProjectRef {
            slug: slug.clone(),
            root: self.home().root().to_path_buf(),
        }))
    }

    fn has_project(&self, project: &ProjectSlug) -> Result<bool, WorkError> {
        Ok(PublishedRecord::load(self.home(), project)
            .map_err(|error| WorkError::refused(error.to_string()))?
            .is_some())
    }

    /// Refuses the first todo of `project` on a home computer while a build
    /// computer that answers keeps the project's list.
    pub(super) fn admit_first_todo(&self, project: &ProjectSlug) -> Result<(), WorkError> {
        if self.is_build_computer()? || todo_lists::has_todos(self.home(), project)? {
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
        if matches!(
            todo_lists::known(self.home(), project)?,
            Some(Keeper::At(_))
        ) {
            return Ok(ListPresence::Nothing);
        }
        if todo_lists::has_todos(self.home(), project)? {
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

    /// Whether pickup hands out `project`'s todos here. On a build computer
    /// that has some it first finds out whether the list is its own.
    pub(super) fn hands_out(&self, project: &ProjectSlug) -> Result<bool, WorkError> {
        if !todo_lists::served_here(self.home(), self.is_build_computer()?, project)? {
            return Ok(false);
        }
        Ok(match self.keeper(project) {
            Ok(keeper) => keeper == Keeper::Here,
            Err(error) => {
                tracing::info!(event = "todos_kept_back", %project, %error);
                false
            }
        })
    }

    pub(super) fn is_build_computer(&self) -> Result<bool, WorkError> {
        Ok(Configuration::load_global(self.home())?.runner_build_computer()?)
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
