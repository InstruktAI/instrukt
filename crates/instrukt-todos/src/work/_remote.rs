//! What a session on the computer a todo runs on sends to the todo's home
//! computer, and how home carries it out
//! (`project/instrukt/spec/feature/work/todos`, "Commands from the computer
//! a todo runs on").
//!
//! A request is one typed operation on one todo, never a command line. Home
//! runs the same operation it runs for its own sessions.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::capabilities::Action;
use instrukt_core::config::{self, AgentSelection, Agents, Env, Module};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::machine::MachineId;
use instrukt_core::publication::PublishedRecord;
use instrukt_core::state_db::StateRead;
use instrukt_runner::interfaces::{PeerCommands, PeerMessage, ProjectRef};
use instrukt_runner::transport::peers::{PeerError, Peers, Question};
use instrukt_runtime::RuntimeRegistry;
use serde::{Deserialize, Serialize};

use super::_error::WorkError;
use super::_handover;
use super::_model::{TodoId, digest_of};
use super::_placement::{self, RemoteCommand};
use super::_session::Session;
use super::{
    AttemptRequest, AttemptResolution, Checkout, Clock, GitHubAccess, NativeBinding, StampRequest,
    StoppedChild, TodoAddress, TodoView, Work, recorded_assignment,
};

/// An operation a session elsewhere may ask for on its own todo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum RemoteOperation {
    WriteArtifact {
        name: String,
        content: String,
    },
    Show,
    ReadArtifact {
        name: String,
    },
    Stamp {
        request: StampRequest,
    },
    /// Reserves a worker, to run on `selection` there.
    ReserveAttempt {
        role: RoleName,
        procedure: Option<String>,
        args: Option<String>,
        brief: String,
        selection: Option<AgentSelection>,
    },
    /// Records the session that took up a reservation.
    BindAttempt {
        role: RoleName,
        attempt: u64,
        session: SessionRef,
        worktree: Option<PathBuf>,
        branch: Option<String>,
        base: Option<CommitSha>,
    },
    ResolveAttempt {
        role: RoleName,
        attempt: u64,
        reason: String,
        evidence: Option<StoppedChild>,
    },
}

impl RemoteOperation {
    /// The action a role needs a grant for.
    fn action(&self) -> Action {
        match self {
            Self::Show => Action::TodoRead,
            Self::ReadArtifact { .. } => Action::ArtifactRead,
            Self::WriteArtifact { .. } => Action::ArtifactWrite,
            Self::Stamp { .. } => Action::Stamp,
            Self::ReserveAttempt { .. }
            | Self::BindAttempt { .. }
            | Self::ResolveAttempt { .. } => Action::AssignmentWrite,
        }
    }
}

/// One operation as it travels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRequest {
    pub project: ProjectSlug,
    pub todo: TodoId,
    pub slug: TodoSlug,
    pub generation: u32,
    /// Names this command, the same each time it is sent.
    pub command: String,
    pub session: SessionRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<Checkout>,
    pub operation: RemoteOperation,
}

/// What home answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RemoteReply {
    /// The operation's own result.
    Done {
        result: serde_json::Value,
    },
    /// The command was applied when it first arrived.
    AlreadyApplied {
        revision: u64,
    },
    Refused {
        reason: String,
    },
    /// Home could not carry it out; its log holds the reason.
    Failed,
}

/// Why a command did not get home's answer.
#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("the todo's home computer did not confirm this command; it may have recorded it")]
    Unconfirmed,
    #[error(transparent)]
    Peer(PeerError),
    #[error("the todo's home computer sent something this instrukt cannot read: {0}")]
    Unreadable(#[from] serde_json::Error),
}

/// Sends `request` to `home`, up to `attempts` times under its one name, and
/// returns the first answer.
pub fn send(
    peers: &Peers,
    home: &MachineId,
    request: &RemoteRequest,
    patience: Duration,
    attempts: usize,
) -> Result<RemoteReply, RemoteError> {
    let body = serde_json::to_vec(&PeerMessage::Work(serde_json::to_value(request)?))?;
    for _ in 0..attempts {
        match peers.ask(home, body.clone(), patience) {
            Ok(answer) => return Ok(serde_json::from_slice(&answer)?),
            Err(PeerError::Unconfirmed) => {}
            Err(error) => return Err(RemoteError::Peer(error)),
        }
    }
    Err(RemoteError::Unconfirmed)
}

impl Work {
    /// Carries out the request in `question` on this record and returns the
    /// answer as it travels. The computer it came from is the one the
    /// transport vouches for.
    pub fn answer(
        self,
        project: &ProjectRef,
        question: &Question,
    ) -> Result<Vec<u8>, serde_json::Error> {
        let reply = match serde_json::from_slice::<RemoteRequest>(&question.body) {
            Ok(request) => self.carry_out(project, question, request),
            Err(error) => RemoteReply::Refused {
                reason: format!("this instrukt cannot read the command: {error}"),
            },
        };
        serde_json::to_vec(&reply)
    }

    fn carry_out(
        self,
        project: &ProjectRef,
        question: &Question,
        request: RemoteRequest,
    ) -> RemoteReply {
        let cwd = request
            .checkout
            .as_ref()
            .map(|checkout| checkout.root.clone())
            .unwrap_or_default();
        let selection = match &request.operation {
            RemoteOperation::ReserveAttempt { selection, .. } => selection.clone(),
            _ => None,
        };
        let work = self.for_remote(RemoteCommand {
            todo: request.todo,
            computer: question.from.clone(),
            generation: request.generation,
            operation: request.command,
            request: digest_of(&String::from_utf8_lossy(&question.body)).to_string(),
            session: request.session,
            checkout: request.checkout,
            selection,
        });
        let todo = &request.slug;
        if let Err(error) = work.admit_role(request.operation.action()) {
            return refusal(error);
        }
        if let Err(error) = work.take_commits(project, todo) {
            return refusal(error);
        }
        let done = match request.operation {
            RemoteOperation::Show => work
                .show(
                    project,
                    &TodoAddress {
                        slug: todo.clone(),
                        identity: None,
                    },
                )
                .map(|view| reply(&without_contents(view))),
            RemoteOperation::ReadArtifact { name } => work
                .read_artifact(
                    project,
                    &TodoAddress {
                        slug: todo.clone(),
                        identity: None,
                    },
                    &name,
                )
                .map(|content| reply(&content)),
            RemoteOperation::WriteArtifact { name, content } => work
                .write_artifact(project, todo, &name, &content)
                .map(|mut written| {
                    written.value.content = None;
                    reply(&written)
                }),
            RemoteOperation::Stamp {
                request: StampRequest::Approval { .. } | StampRequest::CarriedApproval { .. },
            } => Err(WorkError::refused(
                "a person's approval is recorded on the todo's home computer or on GitHub",
            )),
            RemoteOperation::Stamp { request } => work
                .stamp(project, todo, &request, &cwd, None)
                .map(|stamped| reply(&stamped)),
            RemoteOperation::ReserveAttempt {
                role,
                procedure,
                args,
                brief,
                selection: _,
            } => work
                .prepare_attempt(
                    project,
                    &AttemptRequest {
                        todo,
                        role: &role,
                        procedure: procedure.as_deref(),
                        args: args.as_deref(),
                        brief: &brief,
                    },
                )
                .map(|reserved| reply(&reserved)),
            RemoteOperation::BindAttempt {
                role,
                attempt,
                session,
                worktree,
                branch,
                base,
            } => work
                .bind_attempt(
                    project,
                    &NativeBinding {
                        todo,
                        role: &role,
                        attempt,
                        session: &session,
                        worktree: worktree.as_deref(),
                        branch: branch.as_deref(),
                        base: base.as_ref(),
                    },
                )
                .map(|()| reply(&())),
            RemoteOperation::ResolveAttempt {
                role,
                attempt,
                reason,
                evidence,
            } => work
                .resolve_native_attempt(
                    project,
                    &AttemptResolution {
                        todo,
                        role: &role,
                        attempt,
                        reason: &reason,
                        evidence: evidence.as_ref(),
                    },
                )
                .map(|resolved| reply(&resolved)),
        };
        done.unwrap_or_else(refusal)
    }

    /// Holds the remote session to the grants of the role this record binds it
    /// under, as its own commands here are. One not bound yet has no role to
    /// hold it to.
    fn admit_role(&self, action: Action) -> Result<(), WorkError> {
        let (Some(command), Some(db)) = (self.remote(), StateRead::open(self.home())?) else {
            return Ok(());
        };
        let Some(assignment) = recorded_assignment(&db, &command.session, &[])? else {
            return Ok(());
        };
        let grants = Agents::load(self.home())?.capabilities(assignment.role.as_str())?;
        let owned = assignment.todo.as_deref() == Some(command.todo.as_str());
        if grants.admits(action, owned) {
            return Ok(());
        }
        Err(WorkError::refused(grants.refusal(action, "this todo")))
    }

    /// Takes the commits a remote command's checkout names, once the command
    /// is admitted to its todo.
    fn take_commits(&self, project: &ProjectRef, todo: &TodoSlug) -> Result<(), WorkError> {
        let mut s = Session::open_read(self, project)?;
        let index = s.enter(todo)?;
        let record = &s.items[index].record;
        match self.remote() {
            Some(command) => match &command.checkout {
                Some(checkout) => _handover::receive(&s, record, command, checkout),
                None => Ok(()),
            },
            None => Ok(()),
        }
    }
}

/// This computer's answers to commands on its todos from the computers they
/// run on, for the runner to host.
pub struct RemoteCommands {
    home: Home,
    env: Env,
    clock: Clock,
    runtimes: RuntimeRegistry,
    github: Arc<GitHubAccess>,
}

impl RemoteCommands {
    pub fn new(
        home: Home,
        env: Env,
        clock: Clock,
        runtimes: RuntimeRegistry,
        github: Arc<GitHubAccess>,
    ) -> Self {
        Self {
            home,
            env,
            clock,
            runtimes,
            github,
        }
    }

    /// The checkout of the project `question` names, where this computer
    /// keeps its todos.
    fn project(&self, question: &Question) -> Result<Option<ProjectRef>, WorkError> {
        let Ok(request) = serde_json::from_slice::<RemoteRequest>(&question.body) else {
            return Ok(None);
        };
        let published = PublishedRecord::load(&self.home, &request.project)
            .map_err(|error| WorkError::refused(error.to_string()));
        let Some(record) = published.inspect_err(|error| {
            tracing::warn!(event = "remote_command_project_unreadable", %error);
        })?
        else {
            return Ok(None);
        };
        let kept = config::module_enabled(&self.home, Some(&record.checkout), Module::Todos)?;
        Ok(kept.then_some(ProjectRef {
            slug: request.project,
            root: record.checkout,
        }))
    }
}

impl PeerCommands for RemoteCommands {
    fn answer(&self, question: &Question) -> Option<Vec<u8>> {
        let answered = match self.project(question) {
            Ok(Some(project)) => Work::new(
                self.home.clone(),
                self.env.clone(),
                self.clock.clone(),
                self.runtimes.clone(),
            )
            .with_github(self.github.clone())
            .answer(&project, question),
            Ok(None) => serde_json::to_vec(&refusal(_placement::outside())),
            Err(error) => serde_json::to_vec(&refusal(error)),
        };
        answered
            .inspect_err(|error| tracing::error!(event = "remote_command_unanswered", %error))
            .ok()
    }
}

fn refusal(error: WorkError) -> RemoteReply {
    match error {
        WorkError::AlreadyApplied { revision } => RemoteReply::AlreadyApplied { revision },
        WorkError::Refused(reason) => RemoteReply::Refused { reason },
        // What went wrong names this computer's folders and stays here.
        other => {
            tracing::warn!(event = "remote_command_failed", error = %other);
            RemoteReply::Failed
        }
    }
}

fn reply<T: Serialize>(result: &T) -> RemoteReply {
    match serde_json::to_value(result) {
        Ok(result) => RemoteReply::Done { result },
        Err(error) => {
            tracing::error!(event = "remote_result_unencodable", %error);
            RemoteReply::Failed
        }
    }
}

/// `view` without what its artifacts say, which a caller reads one by one.
fn without_contents(mut view: TodoView) -> TodoView {
    for artifact in &mut view.record.artifacts {
        for version in &mut artifact.versions {
            version.content = None;
        }
    }
    view
}
