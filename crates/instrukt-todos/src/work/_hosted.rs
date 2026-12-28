//! Todos whose sessions run here while their record is on another computer,
//! their home (`project/instrukt/spec/feature/work/todos`, "Commands from the
//! computer a todo runs on").
//!
//! This computer keeps only where such a todo's record is. Each operation on
//! it is asked of its home and answers with what home recorded, in the types
//! the operation has here, so callers do not tell the two apart.

use std::path::Path;
use std::time::Duration;

use instrukt_core::config::{AgentSelection, Configuration};
use instrukt_core::ids::{ProjectSlug, SessionRef, TodoSlug};
use instrukt_core::machine::{self, MachineId};
use instrukt_core::state_db::rusqlite::{OptionalExtension as _, params};
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use instrukt_runner::computer_fleet;
use instrukt_runner::interfaces::ProjectRef;
use instrukt_runner::transport::peers::Peers;
use serde::de::DeserializeOwned;

use super::_error::WorkError;
use super::_model::TodoId;
use super::_remote::{self, RemoteOperation, RemoteReply, RemoteRequest};
use super::{
    _handover, AttemptRequest, AttemptResolution, Binding, Checkout, NativeBinding, Outcome,
    ReflectionStatus, ReservedAttempt, StampRequest, TodoView, Version, Work,
};
use crate::evidence::{Actor, StampRecord};

/// How long one wait for home's answer lasts, and how often a command is
/// sent under its one name before its outcome is reported as unknown.
const PATIENCE: Duration = Duration::from_secs(20);
const ATTEMPTS: usize = 3;

/// A todo that runs here, and where its record is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostedTodo {
    pub todo: TodoId,
    pub project: ProjectSlug,
    pub slug: TodoSlug,
    pub home: MachineId,
    pub generation: u32,
}

/// What home made of an operation.
pub(super) enum Answer<T> {
    Done(T),
    /// It was applied, and the answer that said how was lost.
    Applied,
}

/// An operation's todo at its home.
pub(super) struct Elsewhere<'w> {
    work: &'w Work,
    root: &'w Path,
    hosted: HostedTodo,
}

impl Work {
    /// Keeps that `hosted` runs here, in place of an earlier stay of it.
    pub fn host(&self, hosted: &HostedTodo) -> Result<(), WorkError> {
        let mut db = StateDb::open(self.home())?;
        let path = db.path().to_path_buf();
        db.write(|tx| {
            tx.execute(
                "INSERT INTO hosted_todos (todo_id, project, slug, home, generation)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (todo_id) DO UPDATE
                 SET project = excluded.project, slug = excluded.slug,
                     home = excluded.home, generation = excluded.generation",
                params![
                    hosted.todo.as_str(),
                    hosted.project.as_str(),
                    hosted.slug.as_str(),
                    hosted.home.as_str(),
                    hosted.generation
                ],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok::<_, WorkError>(())
        })
    }

    /// The home of `slug` when it runs here and is recorded elsewhere. A
    /// command that arrived from elsewhere is always about this record.
    pub(super) fn elsewhere<'w>(
        &'w self,
        project: &'w ProjectRef,
        slug: &TodoSlug,
    ) -> Result<Option<Elsewhere<'w>>, WorkError> {
        if self.remote().is_some() {
            return Ok(None);
        }
        let Some(db) = StateRead::open(self.home())? else {
            return Ok(None);
        };
        let row: Option<(String, String, u32)> = db
            .conn()
            .query_row(
                "SELECT todo_id, home, generation FROM hosted_todos
                 WHERE project = ?1 AND slug = ?2",
                params![project.slug.as_str(), slug.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(StateDbError::sqlite(db.path()))?;
        let Some((todo, home, generation)) = row else {
            return Ok(None);
        };
        let damaged = || WorkError::refused(format!("the home computer of `{slug}` is unreadable"));
        Ok(Some(Elsewhere {
            work: self,
            root: &project.root,
            hosted: HostedTodo {
                todo: TodoId::parse(&todo).ok_or_else(damaged)?,
                project: project.slug.clone(),
                slug: slug.clone(),
                home: MachineId::parse(&home).ok_or_else(damaged)?,
                generation,
            },
        }))
    }
}

impl Elsewhere<'_> {
    pub fn caller(&self) -> Result<SessionRef, WorkError> {
        self.config()?.caller(self.work.env())?.ok_or_else(|| {
            WorkError::refused(format!(
                "`{}` is recorded on another computer, which takes commands from the todo's agent sessions only",
                self.hosted.slug
            ))
        })
    }

    pub fn config(&self) -> Result<Configuration, WorkError> {
        Ok(Configuration::load(self.work.home(), Some(self.root))?)
    }

    /// Asks home for an operation that reads nothing of this checkout.
    pub fn ask<T: DeserializeOwned>(
        &self,
        operation: RemoteOperation,
    ) -> Result<Answer<T>, WorkError> {
        self.send(operation, None)
    }

    /// Asks home for an operation on this checkout, whose commits it is
    /// given first.
    pub fn ask_with_checkout<T: DeserializeOwned>(
        &self,
        operation: RemoteOperation,
    ) -> Result<Answer<T>, WorkError> {
        let checkout = Checkout::containing(self.root)?
            .ok_or_else(|| WorkError::refused("run this inside the todo's checkout"))?;
        let base = instrukt_core::github::default_branch(self.root)?;
        _handover::publish(&checkout, &base, &self.hosted.todo, self.hosted.generation)?;
        self.send(operation, Some(checkout))
    }

    fn send<T: DeserializeOwned>(
        &self,
        operation: RemoteOperation,
        checkout: Option<Checkout>,
    ) -> Result<Answer<T>, WorkError> {
        let request = RemoteRequest {
            project: self.hosted.project.clone(),
            todo: self.hosted.todo.clone(),
            slug: self.hosted.slug.clone(),
            generation: self.hosted.generation,
            command: instrukt_runner::keyed::request_id()
                .map_err(|error| WorkError::refused(error.to_string()))?,
            session: self.caller()?,
            checkout,
            operation,
        };
        let unreachable = |why: String| {
            WorkError::refused(format!(
                "`{}` is recorded on its home computer, which cannot be reached: {why}; nothing was recorded",
                self.hosted.slug
            ))
        };
        let config = Configuration::load_global(self.work.home())?;
        let fleet = computer_fleet::open(&config)
            .map_err(|_| unreachable("no messaging server is configured here".into()))?;
        let client = fleet
            .client()
            .map_err(|error| unreachable(error.to_string()))?;
        let peers = Peers::new(client, machine::machine_id(self.work.home())?);
        let reply = _remote::send(&peers, &self.hosted.home, &request, PATIENCE, ATTEMPTS)
            .map_err(|error| WorkError::refused(error.to_string()))?;
        match reply {
            RemoteReply::Done { result } => serde_json::from_value(result)
                .map(Answer::Done)
                .map_err(|error| {
                    WorkError::refused(format!("home's answer cannot be read here: {error}"))
                }),
            RemoteReply::AlreadyApplied { .. } => Ok(Answer::Applied),
            RemoteReply::Refused { reason } => Err(WorkError::refused(reason)),
            RemoteReply::Failed => Err(WorkError::refused(
                "the todo's home computer could not carry this out; its log holds the reason",
            )),
        }
    }

    /// What a worker for `procedure`, or `role` without one, runs on here.
    pub fn selection(
        &self,
        role: &instrukt_core::ids::RoleName,
        procedure: Option<&str>,
    ) -> Result<Option<AgentSelection>, WorkError> {
        super::_attempts::selection_here(
            self.work,
            &self.config()?,
            role,
            procedure,
            &[self.caller()?],
        )
    }

    /// Asks home for what it holds; a read is never applied.
    pub fn read<T: DeserializeOwned>(&self, operation: RemoteOperation) -> Result<T, WorkError> {
        match self.ask(operation)? {
            Answer::Done(value) => Ok(value),
            Answer::Applied => Err(self.unreadable()),
        }
    }

    pub fn write_artifact(&self, name: &str, content: &str) -> Result<Outcome<Version>, WorkError> {
        let written = self.ask(RemoteOperation::WriteArtifact {
            name: name.into(),
            content: content.into(),
        })?;
        match written {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied => {
                let (writer, view) = (Actor::Session(self.caller()?), self.view()?);
                let version = view.record.artifact(name).and_then(|artifact| {
                    let mut versions = artifact.versions.iter().rev();
                    versions.find(|version| version.writer == writer)
                });
                self.outcome(version.cloned(), view.reflection)
            }
        }
    }

    pub fn stamp(&self, request: &StampRequest) -> Result<Outcome<StampRecord>, WorkError> {
        if matches!(
            request,
            StampRequest::Approval { .. } | StampRequest::CarriedApproval { .. }
        ) {
            return Err(WorkError::refused(
                "a person's approval is recorded on the todo's home computer or on GitHub",
            ));
        }
        let stamped = self.ask_with_checkout(RemoteOperation::Stamp {
            request: request.clone(),
        })?;
        match stamped {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied => {
                let (actor, view) = (Actor::Session(self.caller()?), self.view()?);
                let mut stamps = view.record.stamps.iter().rev();
                let stamp = stamps.find(|stamp| stamp.actor == actor);
                self.outcome(stamp.cloned(), view.reflection)
            }
        }
    }

    pub fn prepare_attempt(
        &self,
        request: &AttemptRequest<'_>,
    ) -> Result<ReservedAttempt, WorkError> {
        let reserving = RemoteOperation::ReserveAttempt {
            role: request.role.clone(),
            procedure: request.procedure.map(str::to_owned),
            args: request.args.map(str::to_owned),
            brief: request.brief.into(),
            selection: self.selection(request.role, request.procedure)?,
        };
        match self.ask_with_checkout(reserving.clone())? {
            Answer::Done(reserved) => Ok(reserved),
            // This call reserved it and nothing was started for it yet. Asked
            // anew, home names the reservation and admits no start of its own.
            Answer::Applied => match self.ask_with_checkout(reserving)? {
                Answer::Done(mut reserved) => {
                    let ReservedAttempt { assignment, .. } = &mut reserved;
                    assignment.dispatch_allowed = true;
                    Ok(reserved)
                }
                Answer::Applied => Err(self.unreadable()),
            },
        }
    }

    pub fn bind_attempt(&self, request: &NativeBinding<'_>) -> Result<(), WorkError> {
        let bound = self.ask_with_checkout(RemoteOperation::BindAttempt {
            role: request.role.clone(),
            attempt: request.attempt,
            session: request.session.clone(),
            worktree: request.worktree.map(Path::to_path_buf),
            branch: request.branch.map(str::to_owned),
            base: request.base.cloned(),
        })?;
        match bound {
            Answer::Done(()) | Answer::Applied => Ok(()),
        }
    }

    pub fn resolve_attempt(
        &self,
        request: &AttemptResolution<'_>,
    ) -> Result<Outcome<Binding>, WorkError> {
        let resolved = self.ask_with_checkout(RemoteOperation::ResolveAttempt {
            role: request.role.clone(),
            attempt: request.attempt,
            reason: request.reason.into(),
            evidence: request.evidence.cloned(),
        })?;
        match resolved {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied => {
                let view = self.view()?;
                let mut bindings = view.record.bindings.iter();
                let binding = bindings.find(|binding| {
                    &binding.role == request.role && binding.attempt.number == request.attempt
                });
                self.outcome(binding.cloned(), view.reflection)
            }
        }
    }

    fn view(&self) -> Result<TodoView, WorkError> {
        self.read(RemoteOperation::Show)
    }

    fn outcome<T>(
        &self,
        value: Option<T>,
        reflection: ReflectionStatus,
    ) -> Result<Outcome<T>, WorkError> {
        Ok(Outcome {
            value: value.ok_or_else(|| self.unreadable())?,
            reflection,
            docs_changed: Vec::new(),
        })
    }

    fn unreadable(&self) -> WorkError {
        WorkError::refused(format!(
            "the command was recorded, but its result was lost; see `instrukt todo show {}`",
            self.hosted.slug
        ))
    }
}
