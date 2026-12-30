//! How many of a project's todos are worked on at once
//! (`project/instrukt/spec/feature/runner/work-dispatch`, "Active todo
//! limit").

use std::cell::Cell;
use std::num::NonZeroU32;

use instrukt_core::machine::MachineId;

use crate::executions::Executions;
use crate::interfaces::{Lane, ProjectRef, WorkInterfaceError, WorkPorts, WorkflowAssignments};
use crate::state::{RunnerState, StateError};

/// The places left for new todos in one project's pickup pass (`None` means no
/// configured count limit).
#[derive(Debug)]
pub(crate) struct Places(Cell<Option<usize>>);

impl Places {
    /// No active-todo count limit configured.
    pub(crate) fn unlimited() -> Self {
        Self(Cell::new(None))
    }

    /// What `limit` leaves beside the `running` todos.
    pub(crate) fn beside(running: usize, limit: NonZeroU32) -> Self {
        let limit = usize::try_from(limit.get()).unwrap_or(usize::MAX);
        Self(Cell::new(Some(limit.saturating_sub(running))))
    }

    pub(crate) fn free(&self) -> bool {
        self.0.get().is_none_or(|left| left > 0)
    }

    pub(crate) fn take(&self) {
        if let Some(left) = self.0.get() {
            self.0.set(Some(left.saturating_sub(1)));
        }
    }
}

/// Counts the todos of `project` recorded here whose owner works on this
/// computer, or on the other one `on` names, however that
/// owner was started. A claim whose session is not recorded yet counts too: its
/// start may have been accepted unseen. Not counted, because their owner does
/// nothing until something else happens: a held todo, one waiting on a person,
/// and one whose owner was reported as stopped. A task's run keeps its own
/// time. A todo whose assignment cannot be read counts.
pub(crate) fn count(
    state: &RunnerState,
    work: &WorkPorts,
    workflow: &dyn WorkflowAssignments,
    project: &ProjectRef,
    on: Option<&MachineId>,
) -> Result<usize, CountError> {
    let stopped = Executions::new(state).stopped()?;
    let todos = work.pickup.active_unheld_todos(project)?;
    Ok(todos
        .iter()
        .filter(|todo| todo.claimed_here)
        .filter(|todo| {
            !stopped.iter().any(|execution| {
                execution.project == project.slug
                    && execution.todo == todo.slug
                    && Some(&execution.session) == todo.claimed_session.as_ref()
            })
        })
        .filter(|todo| match work.placements.placement(project, &todo.slug) {
            Ok(placement) => placement.as_ref().map(|placed| &placed.computer) == on,
            Err(error) => {
                tracing::warn!(event = "active_todo_unassessable", project = %project.slug, todo = %todo.slug, %error);
                true
            }
        })
        .filter(|todo| match workflow.assignment(project, &todo.slug) {
            Ok(assignment) => assignment.is_some_and(|assignment| {
                assignment.lane != Lane::TaskRun && !assignment.waits_on_person
            }),
            Err(error) => {
                tracing::warn!(event = "active_todo_unassessable", project = %project.slug, todo = %todo.slug, %error);
                true
            }
        })
        .count())
}

/// A project's running todos could not be counted.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CountError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    Work(#[from] WorkInterfaceError),
}
