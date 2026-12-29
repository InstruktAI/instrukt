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
use instrukt_core::github::Bot;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::interfaces::GitHubActors as _;
use instrukt_core::machine::MachineId;
use instrukt_core::publication::PublishedRecord;
use instrukt_core::state_db::StateRead;
use instrukt_runner::event_log::DbEventLog;
use instrukt_runner::events::SignalCaller;
use instrukt_runner::fleet_attention::RaiseTarget;
use instrukt_runner::interfaces::{Claimant, Claims as _, PeerCommands, PeerMessage, ProjectRef};
use instrukt_runner::state::RunnerState;
use instrukt_runner::transport::peers::{PeerError, Peers, Question};
use instrukt_runtime::RuntimeRegistry;
use serde::{Deserialize, Serialize};

use super::_error::WorkError;
use super::_handover;
use super::_model::{TodoId, TodoRecord, digest_of};
use super::_placement::{self, RemoteCommand};
use super::_session::Session;
use super::{
    AttemptRequest, AttemptResolution, Checkout, Clock, DriverPlacement, GitHubAccess,
    GitHubCommentStampRequest, NativeBinding, StampRequest, StoppedChild, TodoAddress,
    UpdateRequest, Work, WorkspaceRequest, recorded_assignment,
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
    DiffArtifact {
        name: String,
        old: String,
        new: String,
    },
    /// Enters the todo's workspace as its orchestrator, from the checkout
    /// there.
    Enter {
        role: RoleName,
        evidence: Option<DriverPlacement>,
    },
    /// Takes the execution claim.
    Claim,
    Update {
        request: UpdateRequest,
    },
    /// Records what an owner decided in a GitHub comment.
    Decide {
        request: GitHubCommentStampRequest,
    },
    /// Answers a GitHub comment on the todo.
    Reply {
        comment: String,
        body: String,
    },
    /// Raises a condition about the todo.
    Raise {
        obligation: String,
    },
    /// Who the session's commits are by.
    Author,
}

/// The role a session holds at home and the bot its commits are by. Public
/// names only: the bot's key stays at home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitAuthor {
    pub role: RoleName,
    pub bot: Bot,
}

impl RemoteOperation {
    /// The action a role needs a grant for.
    fn action(&self) -> Action {
        match self {
            Self::Show | Self::Author => Action::TodoRead,
            Self::ReadArtifact { .. } | Self::DiffArtifact { .. } => Action::ArtifactRead,
            Self::WriteArtifact { .. } => Action::ArtifactWrite,
            Self::Stamp { .. } | Self::Decide { .. } => Action::Stamp,
            Self::Enter { .. } | Self::Claim | Self::Reply { .. } => Action::TodoOrchestration,
            Self::Update { .. } => Action::TodoWrite,
            Self::Raise { .. } => Action::AttentionRaise,
            Self::ReserveAttempt { .. }
            | Self::BindAttempt { .. }
            | Self::ResolveAttempt { .. } => Action::AssignmentWrite,
        }
    }

    /// Whether it acts outside the record, where a repeat would act twice.
    pub(super) fn acts_outside(&self) -> bool {
        matches!(self, Self::Reply { .. } | Self::Raise { .. })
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
        let session = request.session;
        let work = self.for_remote(RemoteCommand {
            todo: request.todo,
            computer: question.from.clone(),
            generation: request.generation,
            operation: request.command,
            request: digest_of(&String::from_utf8_lossy(&question.body)).to_string(),
            session: session.clone(),
            checkout: request.checkout,
            selection,
        });
        let todo = &request.slug;
        if let Err(error) = work.admit_role(request.operation.action()) {
            return refusal(error);
        }
        let handing_over = matches!(
            request.operation,
            RemoteOperation::Stamp {
                request: StampRequest::FinalizeReady,
            }
        );
        if let Err(error) = work.take_commits(project, todo, handing_over) {
            return refusal(error);
        }
        let address = TodoAddress {
            slug: todo.clone(),
            identity: None,
        };
        // A handoff commits with its event, as from this computer.
        let events = DbEventLog::new(RunnerState::new(work.home()), work.now());
        let logs = matches!(
            request.operation,
            RemoteOperation::Stamp { .. }
                | RemoteOperation::Update { .. }
                | RemoteOperation::Decide { .. }
        );
        let done = match request.operation {
            RemoteOperation::Show => work.show(project, &address).map(|mut view| {
                drop_contents(&mut view.record);
                reply(&view)
            }),
            RemoteOperation::ReadArtifact { name } => work
                .read_artifact(project, &address, &name)
                .map(|content| reply(&content)),
            RemoteOperation::DiffArtifact { name, old, new } => work
                .diff_artifact(project, &address, &name, &old, &new)
                .map(|lines| reply(&lines)),
            RemoteOperation::WriteArtifact { name, content } => work
                .write_artifact(project, todo, &name, &content)
                .map(|mut written| {
                    written.value.content = None;
                    reply(&written)
                }),
            RemoteOperation::Stamp { request } => work
                .stamp(project, todo, &request, &cwd, Some(&events))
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
            RemoteOperation::Enter { role, evidence } => work
                .workspace_entry(
                    project,
                    &WorkspaceRequest {
                        todo,
                        role: &role,
                        cwd: &cwd,
                        evidence: evidence.as_ref(),
                    },
                )
                .map(|entry| reply(&entry)),
            RemoteOperation::Claim => {
                let claimant = Claimant::Session(session);
                match work.record_claim(project, todo, &claimant) {
                    Ok(claimed) => Ok(reply(&claimed)),
                    Err(error) => Err(WorkError::refused(error.to_string())),
                }
            }
            RemoteOperation::Update { request } => work
                .update(project, todo, request, Some(&events))
                .map(|mut updated| {
                    drop_contents(&mut updated.value.record);
                    reply(&updated)
                }),
            RemoteOperation::Decide { request } => work
                .stamp_from_github_comment(project, todo, &request)
                .map(|stamped| reply(&stamped)),
            RemoteOperation::Reply { comment, body } => work
                .reply_to_github_comment(project, todo, &comment, &body)
                .map(|posted| reply(&posted)),
            RemoteOperation::Raise { obligation } => work
                .raise(project, todo, &session, &obligation)
                .map(|raised| reply(&raised)),
            RemoteOperation::Author => work.author(&session).map(|author| reply(&author)),
        };
        if done.is_ok() && logs {
            // What it recorded is announced at once, as after a command here.
            instrukt_runner::transport::announce(work.home(), work.now());
        }
        done.unwrap_or_else(refusal)
    }

    fn raise(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        session: &SessionRef,
        obligation: &str,
    ) -> Result<String, WorkError> {
        let caller = SignalCaller {
            session: Some(session),
            recorded: None,
        };
        RaiseTarget::resolve(self.home(), &project.root, caller)
            .and_then(|target| {
                target.signal(self, std::slice::from_ref(todo), obligation, || self.now())
            })
            .map_err(|error| WorkError::refused(error.to_string()))
    }

    /// Who the commits of `session` are by, when this record gives it a role.
    fn author(&self, session: &SessionRef) -> Result<Option<CommitAuthor>, WorkError> {
        let Some(db) = StateRead::open(self.home())? else {
            return Ok(None);
        };
        let Some(assignment) = recorded_assignment(&db, session, &[])? else {
            return Ok(None);
        };
        let bot = self
            .github
            .actor(assignment.role.as_str())
            .map_err(|error| WorkError::refused(error.to_string()))?;
        Ok(Some(CommitAuthor {
            role: assignment.role,
            bot,
        }))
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
    /// is admitted to its todo. For a handoff they are then published, which
    /// otherwise waits for the runner's next round.
    fn take_commits(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        handing_over: bool,
    ) -> Result<(), WorkError> {
        let mut s = Session::open_read(self, project)?;
        let index = s.enter(todo)?;
        let record = &s.items[index].record;
        match self.remote() {
            Some(command) => match &command.checkout {
                Some(checkout) => _handover::receive(&s, record, command, checkout)?,
                None => return Ok(()),
            },
            None => return Ok(()),
        }
        if handing_over {
            _handover::publish_branch(&s, record)?;
        }
        Ok(())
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

/// Leaves out what the artifacts say, which a caller reads one by one.
fn drop_contents(record: &mut TodoRecord) {
    for artifact in &mut record.artifacts {
        for version in &mut artifact.versions {
            version.content = None;
        }
    }
}
