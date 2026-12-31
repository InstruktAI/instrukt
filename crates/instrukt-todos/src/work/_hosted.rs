//! Todos recorded on another of the developer's computers, their home
//! (`project/instrukt/spec/feature/work/todos`, "One list for all of a
//! developer's computers").
//!
//! This computer keeps only where a project's list is, and which of its
//! todos run here. Each operation is asked of home and answers with what home
//! recorded, in the types the operation has here, so callers do not tell the
//! two apart.

use std::path::Path;
use std::time::Duration;

use instrukt_core::config::{AgentSelection, Configuration, Module};
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::machine::{self, MachineId};
use instrukt_core::state_db::rusqlite::{OptionalExtension as _, params};
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use instrukt_core::todo_lists::Keeper;
use instrukt_runner::computer_fleet;
use instrukt_runner::interfaces::{ClaimOutcome, ProjectRef};
use instrukt_runner::transport::peers::{PeerError, Peers};
use instrukt_runner::worktree_submission::{self, WorktreeSubmission};
use serde::de::DeserializeOwned;

use super::_error::WorkError;
use super::_model::{TodoAddress, TodoId, TodoRecord};
use super::_placement::Stay;
use super::_remote::{self, RemoteError, RemoteOperation, RemoteReply, RemoteRequest};
use super::{
    _handover, AttemptRequest, AttemptResolution, Binding, Checkout, Checkouts, CommitAuthor,
    CreateRequest, DriverPlacement, GitHubCommentStampRequest, GitHubReplyOutcome, Listing,
    NativeBinding, Outcome, ReflectionStatus, ReservedAttempt, Selection, StampRequest, TodoView,
    UpdateReport, UpdateRequest, Version, Work, WorkspaceEntry,
};
use crate::evidence::{Actor, StampRecord};

/// How long one wait for home's answer lasts, and how often a command is
/// sent under its one name before its outcome is reported as unknown.
const PATIENCE: Duration = Duration::from_secs(20);
const ATTEMPTS: usize = 3;

/// How long home may take to say that it is there. It answers one question at
/// a time, so another one can be before this.
const REACH_WAIT: Duration = Duration::from_secs(10);

/// Whether `slug` runs here and is recorded elsewhere.
pub(super) fn hosted_here(
    db: &StateRead,
    project: &ProjectSlug,
    slug: &TodoSlug,
) -> Result<bool, StateDbError> {
    db.conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM hosted_todos WHERE project = ?1 AND slug = ?2)",
            params![project.as_str(), slug.as_str()],
            |row| row.get(0),
        )
        .map_err(StateDbError::sqlite(db.path()))
}

/// What home made of an operation.
pub(super) enum Answer<T> {
    Done(T),
    /// It was applied, and the answer that said how was lost. The todo as it
    /// is now, unless home could not say.
    Applied(Option<Box<TodoView>>),
}

/// Another computer's record, and what of it an operation is about.
pub(super) struct Elsewhere<'w> {
    work: &'w Work,
    root: &'w Path,
    project: &'w ProjectSlug,
    home: MachineId,
    /// The todo; `None` for the list as a whole.
    todo: Option<TodoAddress>,
    /// The todo's stay on this computer, for a command given in its checkout.
    stay: Option<Stay>,
}

impl Work {
    /// Keeps that `hosted` runs here for `home`, in place of an earlier stay
    /// of it or of another todo of its name.
    pub(super) fn keep_hosted(
        &self,
        home: &MachineId,
        hosted: &instrukt_runner::interfaces::HostedTodo,
    ) -> Result<(), WorkError> {
        let mut db = StateDb::open(self.home())?;
        let path = db.path().to_path_buf();
        db.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO hosted_todos (todo_id, project, slug, home, generation)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    hosted.todo,
                    hosted.project.as_str(),
                    hosted.slug.as_str(),
                    home.as_str(),
                    hosted.generation
                ],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok::<_, WorkError>(())
        })
    }

    /// The home of `slug` when it is recorded elsewhere. A command that
    /// arrived from elsewhere is always about this record.
    pub(super) fn elsewhere<'w>(
        &'w self,
        project: &'w ProjectRef,
        slug: &TodoSlug,
    ) -> Result<Option<Elsewhere<'w>>, WorkError> {
        let address = TodoAddress {
            slug: slug.clone(),
            identity: None,
        };
        self.elsewhere_at(project, &address)
    }

    /// [`Work::elsewhere`] for a todo named by `address`.
    pub(super) fn elsewhere_at<'w>(
        &'w self,
        project: &'w ProjectRef,
        address: &TodoAddress,
    ) -> Result<Option<Elsewhere<'w>>, WorkError> {
        if self.remote().is_some() {
            return Ok(None);
        }
        // One that runs here names its stay. Home knows whether it lasts.
        let there = match self.staying(&project.slug, &address.slug)? {
            Some((home, stay)) => Some((home, Some(stay))),
            None => self.list_elsewhere(project)?.map(|list| (list.home, None)),
        };
        Ok(there.map(|(home, stay)| Elsewhere {
            work: self,
            root: &project.root,
            project: &project.slug,
            home,
            todo: Some(address.clone()),
            stay,
        }))
    }

    /// The home of `project`'s list when that is another computer.
    pub(super) fn list_elsewhere<'w>(
        &'w self,
        project: &'w ProjectRef,
    ) -> Result<Option<Elsewhere<'w>>, WorkError> {
        // Without todos a project has no list to look for.
        if self.remote().is_some() || !self.is_build_computer()? {
            return Ok(None);
        }
        let config = Configuration::load(self.home(), Some(&project.root))?;
        let here = config.project()?.as_ref() == Some(&project.slug);
        if here && !config.module_enabled(Module::Todos)? {
            return Ok(None);
        }
        Ok(match self.keeper(&project.slug)? {
            Keeper::Here => None,
            Keeper::At(home) => Some(Elsewhere {
                work: self,
                root: &project.root,
                project: &project.slug,
                home,
                todo: None,
                stay: None,
            }),
        })
    }

    /// The home of `slug` and its stay here, when it runs here for another
    /// computer.
    fn staying(
        &self,
        project: &ProjectSlug,
        slug: &TodoSlug,
    ) -> Result<Option<(MachineId, Stay)>, WorkError> {
        let Some(db) = StateRead::open(self.home())? else {
            return Ok(None);
        };
        let row: Option<(String, String, u32)> = db
            .conn()
            .query_row(
                "SELECT todo_id, home, generation FROM hosted_todos
                 WHERE project = ?1 AND slug = ?2",
                params![project.as_str(), slug.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(StateDbError::sqlite(db.path()))?;
        let Some((todo, home, generation)) = row else {
            return Ok(None);
        };
        let damaged = || WorkError::refused(format!("the home computer of `{slug}` is unreadable"));
        let stay = Stay {
            todo: TodoId::parse(&todo).ok_or_else(damaged)?,
            generation,
        };
        Ok(Some((MachineId::parse(&home).ok_or_else(damaged)?, stay)))
    }
}

/// Whether `root` is a checkout on the work branch of `slug`.
fn on_work_branch(root: &Path, slug: &TodoSlug) -> Result<bool, WorkError> {
    Ok(match Checkouts::Here.containing(root)? {
        Some(root) => Checkouts::Here.branch(&root)? == format!("{slug}/work"),
        None => false,
    })
}

impl Work {
    /// The todo that runs here for another computer in whose checkout `dir`
    /// lies.
    fn hosted_at(&self, dir: &Path) -> Result<Option<(ProjectRef, TodoSlug)>, WorkError> {
        let Some(root) = Checkouts::Here.containing(dir)? else {
            return Ok(None);
        };
        self.hosted_in(&root)
    }

    /// [`Work::hosted_at`] for the root of a checkout.
    fn hosted_in(&self, root: &Path) -> Result<Option<(ProjectRef, TodoSlug)>, WorkError> {
        let branch = Checkouts::Here.branch(root)?;
        let Some(slug) = branch
            .strip_suffix("/work")
            .and_then(|slug| TodoSlug::parse(slug).ok())
        else {
            return Ok(None);
        };
        let project = match self.project_at(root) {
            Ok(project) => project,
            Err(WorkError::NoProject) => return Ok(None),
            Err(error) => return Err(error),
        };
        let hosted = self.staying(&project.slug, &slug)?.is_some();
        Ok(hosted.then_some((project, slug)))
    }

    /// Whether `dir` is the checkout of a todo recorded on another computer.
    pub fn runs_for_another(&self, dir: &Path) -> Result<bool, WorkError> {
        Ok(self.hosted_at(dir)?.is_some())
    }

    /// [`Work::runs_for_another`] for a caller that has the checkout's root.
    pub fn checkout_runs_for_another(&self, root: &Path) -> Result<bool, WorkError> {
        Ok(self.hosted_in(root)?.is_some())
    }

    /// Whether what a command in the checkout `root` acts on is recorded on
    /// another computer.
    pub fn recorded_elsewhere(&self, root: &Path) -> Result<bool, WorkError> {
        if self.checkout_runs_for_another(root)? {
            return Ok(true);
        }
        match self.project_at(root) {
            Ok(project) => Ok(self.list_elsewhere(&project)?.is_some()),
            Err(WorkError::NoProject) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Who the calling session's commits in `dir` are by, as the todo's home
    /// has it; `None` outside such a checkout, outside a session, and for a
    /// session without a role there.
    pub fn author_elsewhere(&self, dir: &Path) -> Result<Option<CommitAuthor>, WorkError> {
        let Some((project, slug)) = self.hosted_at(dir)? else {
            return Ok(None);
        };
        let Some(home) = self.elsewhere(&project, &slug)? else {
            return Ok(None);
        };
        // A person's own commit is by them.
        if home.config()?.caller(self.env())?.is_none() {
            return Ok(None);
        }
        home.read(RemoteOperation::Author)
    }

    /// Raises a condition about `todos` at the home that records them, and
    /// returns its identity there; `None` when that is this computer.
    pub fn raise_elsewhere(
        &self,
        dir: &Path,
        todos: &[TodoSlug],
        obligation: &str,
    ) -> Result<Option<String>, WorkError> {
        let raise = RemoteOperation::Raise {
            todos: todos.to_vec(),
            obligation: obligation.into(),
        };
        let staying = self.hosted_at(dir)?;
        if let Some((project, slug)) = staying.filter(|(_, slug)| todos == [slug.clone()]) {
            let home = self.elsewhere(&project, &slug)?;
            return home.map(|home| home.read(raise)).transpose();
        }
        let Some(root) = Checkouts::Here.containing(dir)? else {
            return Ok(None);
        };
        let project = match self.project_at(&root) {
            Ok(project) => project,
            Err(WorkError::NoProject) => return Ok(None),
            Err(error) => return Err(error),
        };
        let home = self.list_elsewhere(&project)?;
        home.map(|home| home.read(raise)).transpose()
    }
}

impl Elsewhere<'_> {
    /// Whether the command is given in the checkout the todo runs in.
    pub fn in_its_checkout(&self) -> Result<bool, WorkError> {
        Ok(match (&self.stay, &self.todo) {
            (Some(_), Some(todo)) => on_work_branch(self.root, &todo.slug)?,
            _ => false,
        })
    }

    /// What the operation is about, for a person to read.
    fn subject(&self) -> String {
        match &self.todo {
            Some(todo) => format!("`{}`", todo.slug),
            None => format!("the todo list of `{}`", self.project),
        }
    }

    fn session(&self) -> Result<Option<SessionRef>, WorkError> {
        Ok(self.config()?.caller(self.work.env())?)
    }

    /// Who the changes given here are by, as home records them; `None` for a
    /// person, whose name home reads from its own Git.
    fn wrote(&self, actor: &Actor) -> Result<bool, WorkError> {
        Ok(match (self.session()?, actor) {
            (Some(session), Actor::Session(by)) => session == *by,
            (None, Actor::Person { .. }) => true,
            _ => false,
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

    /// Asks home for an operation on the todo's checkout here, whose commits
    /// it is given first. A todo that does not run here has none here.
    pub fn ask_with_checkout<T: DeserializeOwned>(
        &self,
        operation: RemoteOperation,
    ) -> Result<Answer<T>, WorkError> {
        let stay = match &self.stay {
            Some(stay) if self.in_its_checkout()? => stay,
            _ => return self.send(operation, None),
        };
        let checkout = Checkout::containing(self.root)?
            .ok_or_else(|| WorkError::refused("run this inside the todo's checkout"))?;
        let base = instrukt_core::github::default_branch(self.root)?;
        _handover::publish(&checkout, &base, &stay.todo, stay.generation)?;
        self.send(operation, Some(checkout))
    }

    fn send<T: DeserializeOwned>(
        &self,
        operation: RemoteOperation,
        checkout: Option<Checkout>,
    ) -> Result<Answer<T>, WorkError> {
        let session = self.session()?;
        let request = RemoteRequest {
            project: self.project.clone(),
            todo: self.stay.as_ref().map(|stay| stay.todo.clone()),
            slug: self.todo.as_ref().map(|todo| todo.slug.clone()),
            identity: self.todo.as_ref().and_then(|todo| todo.identity.clone()),
            generation: self.stay.as_ref().map(|stay| stay.generation),
            build_computer: self.work.is_build_computer()?,
            command: instrukt_runner::keyed::request_id()
                .map_err(|error| WorkError::refused(error.to_string()))?,
            session,
            checkout,
            operation,
        };
        let unreachable = |why: String| {
            WorkError::refused(format!(
                "your home computer keeps the todos of `{}` and cannot be reached: {why}; nothing was recorded",
                self.project
            ))
        };
        let config = Configuration::load_global(self.work.home())?;
        let fleet = computer_fleet::open(&config)
            .map_err(|_| unreachable("no messaging server is configured here".into()))?;
        let client = fleet
            .client()
            .map_err(|error| unreachable(error.to_string()))?;
        let peers = Peers::new(client, machine::machine_id(self.work.home())?);
        // Without an answer to this nothing was sent that could be recorded.
        if self.stay.is_none() && !_remote::reaches(&peers, &self.home, REACH_WAIT) {
            return Err(unreachable("it does not answer".into()));
        }
        // What acts outside the record is asked once: a repeat would act twice.
        let (patience, attempts) = match &request.operation {
            // Home asks that computer first.
            RemoteOperation::RunOn { .. } => (3 * PATIENCE, 1),
            operation if operation.acts_outside() => (PATIENCE, 1),
            _ => (PATIENCE, ATTEMPTS),
        };
        let reply =
            _remote::send(&peers, &self.home, &request, patience, attempts).map_err(|error| {
                match error {
                    RemoteError::Peer(PeerError::Away) => unreachable("it is not listening".into()),
                    error => WorkError::refused(error.to_string()),
                }
            })?;
        match reply {
            RemoteReply::Done { result } => serde_json::from_value(result)
                .map(Answer::Done)
                .map_err(|error| {
                    WorkError::refused(format!("home's answer cannot be read here: {error}"))
                }),
            RemoteReply::AlreadyApplied { todo, .. } => Ok(Answer::Applied(
                todo.and_then(|todo| serde_json::from_value(todo).ok()),
            )),
            RemoteReply::Refused { reason } => Err(WorkError::refused(reason)),
            RemoteReply::Failed => Err(WorkError::refused(
                "your home computer could not carry this out; its log holds the reason",
            )),
        }
    }

    /// What a worker for `procedure`, or `role` without one, runs on here.
    pub fn selection(
        &self,
        role: &RoleName,
        procedure: Option<&str>,
    ) -> Result<Option<AgentSelection>, WorkError> {
        super::_attempts::selection_here(
            self.work,
            &self.config()?,
            role,
            procedure,
            &self.session()?.into_iter().collect::<Vec<_>>(),
        )
    }

    /// Asks home for what it holds; a read is never applied.
    pub fn read<T: DeserializeOwned>(&self, operation: RemoteOperation) -> Result<T, WorkError> {
        match self.ask(operation)? {
            Answer::Done(value) => Ok(value),
            Answer::Applied(_) => Err(self.unreadable()),
        }
    }

    pub fn write_artifact(&self, name: &str, content: &str) -> Result<Outcome<Version>, WorkError> {
        let written = self.ask(RemoteOperation::WriteArtifact {
            name: name.into(),
            content: content.into(),
        })?;
        match written {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied(now) => {
                let view = self.as_it_is(now)?;
                let mut written = None;
                for version in view.record.artifact(name).iter().flat_map(|a| &a.versions) {
                    if self.wrote(&version.writer)? {
                        written = Some(version.clone());
                    }
                }
                self.outcome(written, view.reflection)
            }
        }
    }

    pub fn stamp(&self, request: &StampRequest) -> Result<Outcome<StampRecord>, WorkError> {
        let stamped = self.ask_with_checkout(RemoteOperation::Stamp {
            request: request.clone(),
        })?;
        if self.in_its_checkout()? && matches!(request, StampRequest::FinalizeReady) {
            self.await_merge();
        }
        match stamped {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied(now) => {
                let view = self.as_it_is(now)?;
                let mut stamped = None;
                for stamp in &view.record.stamps {
                    if self.wrote(&stamp.actor)? {
                        stamped = Some(stamp.clone());
                    }
                }
                self.outcome(stamped, view.reflection)
            }
        }
    }

    /// Leaves this checkout, whose work was handed over, to this computer's
    /// runner, which frees it once that work is on the canonical branch. The
    /// handoff stands without it.
    fn await_merge(&self) {
        let left = || -> Result<(), WorkError> {
            let checkout = Checkout::containing(self.root)?
                .ok_or_else(|| WorkError::refused("the checkout is gone"))?;
            let refused =
                |error: worktree_submission::SubmissionError| WorkError::refused(error.to_string());
            let handed = WorktreeSubmission {
                project: self.project.clone(),
                worktree: checkout.root,
                submission_id: worktree_submission::generate_submission_id().map_err(refused)?,
                branch: checkout.branch,
                head: checkout.head,
                session: self.session()?,
                submitted_at: self.work.now(),
            };
            worktree_submission::await_merge(self.work.home(), &handed).map_err(refused)
        };
        if let Err(error) = left() {
            tracing::warn!(event = "hosted_checkout_not_left", of = self.subject(), %error);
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
            Answer::Applied(_) => match self.ask_with_checkout(reserving)? {
                Answer::Done(mut reserved) => {
                    let ReservedAttempt { assignment, .. } = &mut reserved;
                    assignment.dispatch_allowed = true;
                    Ok(reserved)
                }
                Answer::Applied(_) => Err(self.unreadable()),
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
            Answer::Done(()) | Answer::Applied(_) => Ok(()),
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
            Answer::Applied(now) => {
                let view = self.as_it_is(now)?;
                let mut bindings = view.record.bindings.iter();
                let binding = bindings.find(|binding| {
                    &binding.role == request.role && binding.attempt.number == request.attempt
                });
                self.outcome(binding.cloned(), view.reflection)
            }
        }
    }

    pub fn enter(
        &self,
        role: &RoleName,
        evidence: Option<&DriverPlacement>,
    ) -> Result<Option<WorkspaceEntry>, WorkError> {
        let entering = RemoteOperation::Enter {
            role: role.clone(),
            evidence: evidence.cloned(),
        };
        match self.ask_with_checkout(entering.clone())? {
            Answer::Done(entry) => Ok(entry),
            // Entered already: asked anew, home names the entry it recorded.
            Answer::Applied(_) => match self.ask_with_checkout(entering)? {
                Answer::Done(entry) => Ok(entry),
                Answer::Applied(_) => Err(self.unreadable()),
            },
        }
    }

    pub fn claim(&self) -> Result<ClaimOutcome, WorkError> {
        match self.ask(RemoteOperation::Claim)? {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied(_) => Ok(ClaimOutcome::Claimed),
        }
    }

    pub fn update(&self, request: UpdateRequest) -> Result<Outcome<UpdateReport>, WorkError> {
        match self.ask(RemoteOperation::Update { request })? {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied(now) => {
                let view = self.as_it_is(now)?;
                let report = UpdateReport {
                    record: view.record,
                    warnings: Vec::new(),
                };
                self.outcome(Some(report), view.reflection)
            }
        }
    }

    /// Asks home for a new todo.
    pub fn create(mut self, request: CreateRequest) -> Result<Outcome<TodoRecord>, WorkError> {
        self.todo = Some(TodoAddress {
            slug: request.slug.clone(),
            identity: None,
        });
        self.change(RemoteOperation::Create { request })
    }

    /// Asks home to restore withdrawn work.
    pub fn reactivate(&self, key: &str) -> Result<Outcome<TodoRecord>, WorkError> {
        self.change(RemoteOperation::Reactivate { key: key.into() })
    }

    /// Asks home for a change of the todo as a whole.
    pub fn change(&self, operation: RemoteOperation) -> Result<Outcome<TodoRecord>, WorkError> {
        match self.ask(operation)? {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied(now) => {
                let view = self.as_it_is(now)?;
                self.outcome(Some(view.record), view.reflection)
            }
        }
    }

    pub fn list(&self, selection: Selection) -> Result<Listing, WorkError> {
        let mut listing: Listing = self.read(RemoteOperation::List { selection })?;
        for entry in &mut listing.entries {
            // Home says nothing of a claim on itself.
            if entry.record.claim.is_some() && entry.claimed_on.is_none() {
                entry.claimed_on = Some(self.home.clone());
            }
        }
        Ok(listing)
    }

    pub fn decide(
        &self,
        request: &GitHubCommentStampRequest,
    ) -> Result<Outcome<StampRecord>, WorkError> {
        let decided = self.ask(RemoteOperation::Decide {
            request: request.clone(),
        })?;
        match decided {
            Answer::Done(outcome) => Ok(outcome),
            Answer::Applied(now) => {
                let view = self.as_it_is(now)?;
                let comment = Some(request.comment_key.as_str());
                let mut stamps = view.record.stamps.iter().rev();
                let stamp = stamps.find(|stamp| stamp.source_comment_key.as_deref() == comment);
                self.outcome(stamp.cloned(), view.reflection)
            }
        }
    }

    pub fn reply(&self, comment: &str, body: &str) -> Result<GitHubReplyOutcome, WorkError> {
        self.read(RemoteOperation::Reply {
            comment: comment.into(),
            body: body.into(),
        })
    }

    /// The todo a repeated command changed: as home sent it, else asked for.
    fn as_it_is(&self, sent: Option<Box<TodoView>>) -> Result<TodoView, WorkError> {
        match sent {
            Some(view) => Ok(*view),
            None => self.view(),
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
            "the command was recorded, but its result was lost; look up {} with `instrukt todo`",
            self.subject()
        ))
    }
}
