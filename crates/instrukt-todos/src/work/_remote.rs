//! What a build computer asks of the computer that keeps a project's todos,
//! and how that one, home, carries it out
//! (`project/instrukt/spec/feature/work/todos`, "One list for all of a
//! developer's computers").
//!
//! A request is one typed operation on one todo or on the list, never a
//! command line. Home runs the same operation it runs for its own sessions.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::capabilities::Action;
use instrukt_core::config::{self, AgentSelection, Agents, Configuration, Env, Module};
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
use instrukt_runner::interfaces::{
    Claimant, Claims as _, ListPresence, PeerCommands, PeerMessage, ProjectRef, TodoKind,
};
use instrukt_runner::review::RuntimePresence;
use instrukt_runner::state::RunnerState;
use instrukt_runner::transport::peers::{PeerError, Peers, Question};
use instrukt_runner::worktree_submission::{self, WorktreeSubmission};
use instrukt_runtime::RuntimeRegistry;
use serde::{Deserialize, Serialize};

use crate::evidence::artifact_names;

use super::_error::WorkError;
use super::_handover;
use super::_model::{TodoId, TodoRecord, digest_of};
use super::_offered;
use super::_placement::{self, RemoteCommand, Stay};
use super::_session::Session;
use super::_store::Store;
use super::review::{ExemptRequest, RecordRequest};
use super::{
    AttemptRequest, AttemptResolution, Checkout, Clock, CreateRequest, DriverPlacement,
    GitHubAccess, GitHubCommentStampRequest, NativeBinding, Outcome, Selection, StampRequest,
    StoppedChild, TodoAddress, UpdateRequest, Work, WorkspaceRequest, recorded_assignment,
};

/// An operation another computer may ask for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum RemoteOperation {
    WriteArtifact {
        name: String,
        content: String,
    },
    Show,
    /// The todo with its ledger, as home has both.
    ShowAll,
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
    /// Raises a condition about `todos`, or without any about the todo.
    Raise {
        #[serde(default)]
        todos: Vec<TodoSlug>,
        obligation: String,
    },
    /// Who the session's commits are by.
    Author,
    Create {
        request: CreateRequest,
    },
    List {
        selection: Selection,
    },
    Freeze,
    Unfreeze,
    Remove,
    Reactivate {
        key: String,
    },
    ReviewEvidence {
        commit: CommitSha,
    },
    RecordReview {
        request: RecordRequest,
    },
    ExemptFromReview {
        request: ExemptRequest,
    },
    /// Hands a worktree of the sender to integration.
    Submit {
        submission: WorktreeSubmission,
    },
    /// Has the todo run on the computer of this name.
    RunOn {
        computer: String,
    },
    KnownIssues,
    KeepKnownIssue {
        signal: String,
        reason: String,
    },
    ForgetKnownIssue {
        id: String,
    },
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
            Self::Show | Self::ShowAll | Self::Author | Self::List { .. } | Self::KnownIssues => {
                Action::TodoRead
            }
            Self::ReadArtifact { .. } | Self::DiffArtifact { .. } | Self::ReviewEvidence { .. } => {
                Action::ArtifactRead
            }
            Self::WriteArtifact { .. } => Action::ArtifactWrite,
            Self::Stamp { .. }
            | Self::Decide { .. }
            | Self::RecordReview { .. }
            | Self::ExemptFromReview { .. } => Action::Stamp,
            Self::Submit { .. } => Action::CodeCommit,
            Self::Create { request } if request.kind == TodoKind::Bug => Action::BugReport,
            Self::Enter { .. } | Self::Claim | Self::Reply { .. } => Action::TodoOrchestration,
            Self::Update { .. }
            | Self::Create { .. }
            | Self::Freeze
            | Self::Unfreeze
            | Self::Remove
            | Self::Reactivate { .. }
            | Self::RunOn { .. }
            | Self::KeepKnownIssue { .. }
            | Self::ForgetKnownIssue { .. } => Action::TodoWrite,
            Self::Raise { .. } => Action::AttentionRaise,
            Self::ReserveAttempt { .. }
            | Self::BindAttempt { .. }
            | Self::ResolveAttempt { .. } => Action::AssignmentWrite,
        }
    }

    /// Whether it leaves the record as it is.
    fn reads(&self) -> bool {
        matches!(
            self,
            Self::Show
                | Self::ShowAll
                | Self::Author
                | Self::List { .. }
                | Self::ReadArtifact { .. }
                | Self::DiffArtifact { .. }
                | Self::ReviewEvidence { .. }
                | Self::KnownIssues
        )
    }

    /// Whether it is about more than the todo `slug` it is sent for, so that
    /// a stay of that todo admits none of it.
    fn is_list_wide(&self, slug: Option<&TodoSlug>) -> bool {
        match self {
            Self::Reactivate { .. } => true,
            Self::Raise { todos, .. } => todos.iter().any(|todo| Some(todo) != slug),
            _ => self.is_on_the_project(),
        }
    }

    /// Whether it is about the project and no todo that is there already, so
    /// that a role's own project makes it that role's own.
    fn is_on_the_project(&self) -> bool {
        matches!(
            self,
            Self::Create { .. }
                | Self::List { .. }
                | Self::Raise { .. }
                | Self::ReviewEvidence { .. }
                | Self::RecordReview { .. }
                | Self::ExemptFromReview { .. }
                | Self::Submit { .. }
                | Self::KnownIssues
                | Self::KeepKnownIssue { .. }
                | Self::ForgetKnownIssue { .. }
        )
    }

    /// Whether it belongs to the sessions that work on the todo, on the
    /// computer it runs on.
    fn needs_stay(&self) -> bool {
        matches!(
            self,
            Self::ReserveAttempt { .. }
                | Self::BindAttempt { .. }
                | Self::ResolveAttempt { .. }
                | Self::Enter { .. }
                | Self::Claim
                | Self::Author
        )
    }

    /// Whether it acts outside the record, where a repeat would act twice.
    pub(super) fn acts_outside(&self) -> bool {
        matches!(
            self,
            Self::Reply { .. } | Self::Raise { .. } | Self::ForgetKnownIssue { .. }
        )
    }
}

/// One operation as it travels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRequest {
    pub project: ProjectSlug,
    /// The todo's identity and the stay the command is given under, from its
    /// checkout on the computer it runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<TodoId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u32>,
    /// The todo's name; `None` for the list as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<TodoSlug>,
    /// A prefix of the identity of a retained entry of that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// The sender is a build computer. Its word, as its designation is
    /// always its own.
    #[serde(default)]
    pub build_computer: bool,
    /// Names this command, the same each time it is sent.
    pub command: String,
    /// `None` for a person's own command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionRef>,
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
        /// The todo it changed, as it is now under whatever name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        todo: Option<serde_json::Value>,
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
    #[error("your home computer did not confirm this command; it may have recorded it")]
    Unconfirmed,
    #[error(transparent)]
    Peer(PeerError),
    #[error("your home computer sent something this instrukt cannot read: {0}")]
    Unreadable(#[from] serde_json::Error),
}

/// Whether `home` answers within `patience`.
pub fn reaches(peers: &Peers, home: &MachineId, patience: Duration) -> bool {
    serde_json::to_vec(&PeerMessage::Reach).is_ok_and(|body| {
        peers
            .ask(home, body, patience)
            .inspect_err(|error| tracing::debug!(event = "home_computer_silent", %error))
            .is_ok()
    })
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
    let answer = answered(
        attempts,
        || peers.ask(home, body.clone(), patience),
        || std::thread::sleep(patience),
    )?;
    Ok(serde_json::from_slice(&answer)?)
}

/// The first answer to a question asked up to `attempts` times. When nobody
/// listened, `pause` passes before it is asked again: the runner there may be
/// starting again. The question is unconfirmed once any asking may have been
/// heard, and `Away` when none was.
fn answered(
    attempts: usize,
    mut ask: impl FnMut() -> Result<Vec<u8>, PeerError>,
    mut pause: impl FnMut(),
) -> Result<Vec<u8>, RemoteError> {
    let mut outcome = RemoteError::Peer(PeerError::Away);
    for attempt in 1..=attempts {
        match ask() {
            Ok(answer) => return Ok(answer),
            Err(PeerError::Unconfirmed) => outcome = RemoteError::Unconfirmed,
            Err(PeerError::Away) if attempt < attempts => pause(),
            Err(PeerError::Away) => {}
            Err(error) => return Err(RemoteError::Peer(error)),
        }
    }
    Err(outcome)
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
        let here = self.as_itself();
        let reply = match serde_json::from_slice::<RemoteRequest>(&question.body) {
            Ok(request) => {
                let reads = request.operation.reads();
                let command = request.command.clone();
                let mut reply = self.carry_out(project, question, request);
                match &mut reply {
                    // What it recorded is announced at once, as after a
                    // command here.
                    RemoteReply::Done { .. } if !reads => {
                        instrukt_runner::transport::announce(here.home(), here.now());
                    }
                    RemoteReply::AlreadyApplied { todo, .. } => {
                        *todo = here.changed_by(project, &command);
                    }
                    _ => {}
                }
                reply
            }
            Err(error) => RemoteReply::Refused {
                reason: format!("this instrukt cannot read the command: {error}"),
            },
        };
        serde_json::to_vec(&reply)
    }

    /// The todo the command named `operation` changed, as it travels.
    fn changed_by(&self, project: &ProjectRef, operation: &str) -> Option<serde_json::Value> {
        let store = Store::new(self.home(), &project.slug);
        let found = _placement::applied_to(&store, operation).and_then(|id| {
            Ok(id
                .map(|id| self.show_by_id(project, &id))
                .transpose()?
                .flatten())
        });
        let mut view = found
            .inspect_err(|error| tracing::warn!(event = "applied_command_unread", %error))
            .ok()
            .flatten()?;
        drop_contents(&mut view.record);
        serde_json::to_value(&view).ok()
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
        let list_wide = request.operation.is_list_wide(request.slug.as_ref());
        let stay = match (request.todo, request.generation) {
            (Some(todo), Some(generation)) if !list_wide => Some(Stay { todo, generation }),
            _ => None,
        };
        let work = self.for_remote(RemoteCommand {
            stay,
            build_computer: request.build_computer,
            computer: question.from.clone(),
            operation: request.command,
            request: digest_of(&String::from_utf8_lossy(&question.body)).to_string(),
            session: session.clone(),
            checkout: request.checkout,
            selection,
        });
        let work = match work.past_its_stay() {
            Ok(work) => work,
            Err(error) => return refusal(error),
        };
        if let Err(error) = work.admit_command(project, &request.operation, request.slug.as_ref()) {
            return refusal(error);
        }
        let staying = work.remote().is_some_and(|command| command.stay.is_some());
        let operation = match request.operation {
            RemoteOperation::Create { request } => {
                return settled(work.create(project, request).map(reply_changed));
            }
            RemoteOperation::List { selection } => {
                return settled(work.list(project, selection).map(|mut listing| {
                    for entry in &mut listing.entries {
                        keep_summary(&mut entry.record);
                    }
                    reply(&listing)
                }));
            }
            RemoteOperation::Reactivate { key } => {
                return settled(work.reactivate(project, &key).map(reply_changed));
            }
            RemoteOperation::ReviewEvidence { commit } => {
                let evidence = work.review_evidence(project, &commit);
                return settled(evidence.map(|evidence| reply(&evidence)));
            }
            RemoteOperation::RecordReview { request } => {
                return settled(work.take_verdict(project, &request, session));
            }
            RemoteOperation::ExemptFromReview { request } => {
                let request = ExemptRequest {
                    caller: session,
                    ..request
                };
                let taken = commit_id(&request.commit)
                    .and_then(|commit| _offered::take(&project.root, &commit));
                let exempted = taken.and_then(|()| work.exempt_from_review_here(project, &request));
                return settled(exempted.map(|exemption| reply(&exemption)));
            }
            RemoteOperation::Submit { submission } => {
                return settled(work.take_submission(project, submission, session));
            }
            RemoteOperation::KnownIssues => {
                return settled(work.known_issues(project).map(|known| reply(&known)));
            }
            RemoteOperation::KeepKnownIssue { signal, reason } => {
                let kept = work.keep_known_issue(project, &signal, &reason);
                return settled(kept.map(|kept| reply(&kept)));
            }
            RemoteOperation::ForgetKnownIssue { id } => {
                let forgotten = work.forget_known_issue(project, &id);
                return settled(forgotten.map(|()| reply(&())));
            }
            RemoteOperation::Raise { todos, obligation } if list_wide => {
                let raised = work.raise(project, &todos, session.as_ref(), &obligation);
                return settled(raised.map(|identity| reply(&identity)));
            }
            operation => operation,
        };
        let Some(slug) = request.slug else {
            return refusal(WorkError::refused("the command names no todo"));
        };
        let todo = &slug;
        if operation.needs_stay() && !staying {
            return refusal(WorkError::refused(format!(
                "`{todo}` does not run on this computer; `instrukt todo update {todo} --computer <name>` has it run there before it starts"
            )));
        }
        let handing_over = matches!(
            operation,
            RemoteOperation::Stamp {
                request: StampRequest::FinalizeReady,
            }
        );
        let address = TodoAddress {
            slug: todo.clone(),
            identity: request.identity,
        };
        if let Err(error) = work.take_commits(project, &address, handing_over) {
            return refusal(error);
        }
        if operation == RemoteOperation::ShowAll {
            return settled(work.shown_here(project, &address).map(|mut shown| {
                drop_contents(&mut shown.view.record);
                reply(&shown)
            }));
        }
        // A handoff commits with its event, as from this computer.
        let events = DbEventLog::new(RunnerState::new(work.home()), work.now());
        let done = match operation {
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
            RemoteOperation::Claim => named(session).and_then(|session| {
                let claimant = Claimant::Session(session);
                match work.record_claim(project, todo, &claimant) {
                    Ok(claimed) => Ok(reply(&claimed)),
                    Err(error) => Err(WorkError::refused(error.to_string())),
                }
            }),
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
            RemoteOperation::Raise { obligation, .. } => work
                .raise(
                    project,
                    std::slice::from_ref(todo),
                    session.as_ref(),
                    &obligation,
                )
                .map(|raised| reply(&raised)),
            RemoteOperation::Author => {
                named(session).and_then(|session| Ok(reply(&work.author(&session)?)))
            }
            RemoteOperation::Freeze => work.freeze(project, todo).map(reply_changed),
            RemoteOperation::Unfreeze => work.unfreeze(project, todo).map(reply_changed),
            RemoteOperation::Remove => work.remove(project, todo).map(reply_changed),
            RemoteOperation::RunOn { computer } => work
                .run_on(project, todo, &computer)
                .map(|chosen| reply(&chosen)),
            RemoteOperation::ShowAll
            | RemoteOperation::Create { .. }
            | RemoteOperation::List { .. }
            | RemoteOperation::Reactivate { .. }
            | RemoteOperation::ReviewEvidence { .. }
            | RemoteOperation::RecordReview { .. }
            | RemoteOperation::ExemptFromReview { .. }
            | RemoteOperation::Submit { .. }
            | RemoteOperation::KnownIssues
            | RemoteOperation::KeepKnownIssue { .. }
            | RemoteOperation::ForgetKnownIssue { .. } => Err(WorkError::refused(
                "this command is about the list, not about one todo",
            )),
        };
        settled(done)
    }

    fn raise(
        &self,
        project: &ProjectRef,
        todos: &[TodoSlug],
        session: Option<&SessionRef>,
        obligation: &str,
    ) -> Result<String, WorkError> {
        let caller = SignalCaller {
            session,
            recorded: None,
        };
        RaiseTarget::resolve(self.home(), &project.root, caller)
            .and_then(|target| target.signal(self, todos, obligation, || self.now()))
            .map_err(|error| WorkError::refused(error.to_string()))
    }

    /// Judges and records a verdict by `session` elsewhere, once its commits
    /// are here.
    fn take_verdict(
        &self,
        project: &ProjectRef,
        request: &RecordRequest,
        session: Option<SessionRef>,
    ) -> Result<RemoteReply, WorkError> {
        _offered::take(&project.root, &commit_id(&request.head)?)?;
        let request = RecordRequest {
            caller: session,
            ..request.clone()
        };
        let state = RunnerState::new(self.home());
        let presence = RuntimePresence::new(
            self.home(),
            self.env(),
            self.runtimes(),
            &state,
            Some(self),
            &project.slug,
            self.now(),
        );
        Ok(reply(
            &self.record_review_here(project, &request, &presence)?,
        ))
    }

    /// Hands what `session` elsewhere submits to integration here, once its
    /// commits are.
    fn take_submission(
        &self,
        project: &ProjectRef,
        submission: WorktreeSubmission,
        session: Option<SessionRef>,
    ) -> Result<RemoteReply, WorkError> {
        _offered::take(&project.root, &submission.head)?;
        let submission = WorktreeSubmission {
            project: project.slug.clone(),
            session,
            ..submission
        };
        worktree_submission::accept(self.home(), &submission)
            .map_err(|error| WorkError::refused(error.to_string()))?;
        Ok(reply(&()))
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

    /// Takes a command whose stay is over for one on the list, where any
    /// session but those that worked on the todo may still act on it. Its
    /// checkout is of the stay and goes with it.
    fn past_its_stay(mut self) -> Result<Self, WorkError> {
        let over = match (&self.remote, StateRead::open(self.home())?) {
            (Some(command), Some(db)) if command.build_computer => {
                _placement::past_its_stay(db.conn(), db.path(), command)?
            }
            _ => false,
        };
        if let Some(command) = self.remote.as_mut().filter(|_| over) {
            command.stay = None;
            command.checkout = None;
        }
        Ok(self)
    }

    /// Admits a command on the list before any todo it names is looked up,
    /// so a repeat of one that created or renamed a todo is recognised. And
    /// holds the remote session to the grants of the role this record binds
    /// it under, as its own commands here are. One not bound here has no role
    /// to hold it to.
    fn admit_command(
        &self,
        project: &ProjectRef,
        operation: &RemoteOperation,
        todo: Option<&TodoSlug>,
    ) -> Result<(), WorkError> {
        let Some(command) = self.remote() else {
            return Ok(());
        };
        if command.stay.is_none() {
            _placement::admit(&Store::new(self.home(), &project.slug), command, None)?;
        }
        let (Some(session), Some(db)) = (&command.session, StateRead::open(self.home())?) else {
            return Ok(());
        };
        let Some(assignment) = recorded_assignment(&db, session, &[])? else {
            return Ok(());
        };
        let grants = Agents::load(self.home())?.capabilities(assignment.role.as_str())?;
        let action = operation.action();
        let store = Store::new(self.home(), &project.slug);
        let about = match (&command.stay, todo) {
            (Some(stay), _) => Some(stay.todo.clone()),
            (None, Some(slug)) => store.live_id(slug)?,
            (None, None) => None,
        };
        let owned = if operation.is_on_the_project() {
            assignment.project.as_ref() == Some(&project.slug)
        } else {
            about.is_some() && assignment.todo.as_deref() == about.as_ref().map(TodoId::as_str)
        };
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
        address: &TodoAddress,
        handing_over: bool,
    ) -> Result<(), WorkError> {
        let mut s = Session::open_read(self, project)?;
        // This admits every command on a todo, also one that reads nothing of
        // the record itself.
        let index = match address.identity {
            Some(_) => s.locate(address)?,
            None => s.enter(&address.slug)?,
        };
        let record = &s.items[index].record;
        let Some((command, checkout)) = self
            .remote()
            .and_then(|command| Some((command, command.checkout.as_ref()?)))
        else {
            return Ok(());
        };
        _handover::receive(&s, record, command, checkout)?;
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
        // The lists a build computer keeps are used on it alone.
        if Configuration::load_global(&self.home)?.runner_build_computer()? {
            return Ok(None);
        }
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

impl RemoteCommands {
    fn work(&self) -> Work {
        Work::new(
            self.home.clone(),
            self.env.clone(),
            self.clock.clone(),
            self.runtimes.clone(),
        )
        .with_github(self.github.clone())
    }
}

impl PeerCommands for RemoteCommands {
    fn lists(&self, project: &ProjectSlug) -> Option<ListPresence> {
        self.work()
            .list_presence(project)
            .inspect_err(|error| tracing::warn!(event = "list_presence_unread", %project, %error))
            .ok()
    }

    fn answer(&self, question: &Question) -> Option<Vec<u8>> {
        let answered = match self.project(question) {
            Ok(Some(project)) => self.work().answer(&project, question),
            Ok(None) => serde_json::to_vec(&refusal(_placement::outside())),
            Err(error) => serde_json::to_vec(&refusal(error)),
        };
        answered
            .inspect_err(|error| tracing::error!(event = "remote_command_unanswered", %error))
            .ok()
    }
}

fn commit_id(text: &str) -> Result<CommitSha, WorkError> {
    CommitSha::parse(text)
        .map_err(|_| WorkError::refused(format!("`{text}` is not the full id of a commit")))
}

/// The session a command is by, where only one can give it.
fn named(session: Option<SessionRef>) -> Result<SessionRef, WorkError> {
    session.ok_or_else(|| WorkError::refused("only an agent session can give this command"))
}

fn settled(done: Result<RemoteReply, WorkError>) -> RemoteReply {
    done.unwrap_or_else(refusal)
}

fn reply_changed(mut outcome: Outcome<TodoRecord>) -> RemoteReply {
    drop_contents(&mut outcome.value);
    reply(&outcome)
}

/// Leaves of `record` what a list shows of it.
fn keep_summary(record: &mut TodoRecord) {
    record.artifacts.clear();
    record.stamps.clear();
    record.bindings.clear();
    record.hold_history.clear();
}

fn refusal(error: WorkError) -> RemoteReply {
    match error {
        WorkError::AlreadyApplied { revision } => RemoteReply::AlreadyApplied {
            revision,
            todo: None,
        },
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

/// Leaves out what the artifacts say, which a caller reads one by one, but
/// for the todo's current intent.
fn drop_contents(record: &mut TodoRecord) {
    for artifact in &mut record.artifacts {
        let intent = artifact.name.as_str() == artifact_names::INPUT;
        let versions = artifact.versions.iter_mut().rev();
        for version in versions.skip(usize::from(intent)) {
            version.content = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What asking as often as there are `replies` comes to, and how many
    /// pauses it took.
    fn asked(replies: Vec<Result<Vec<u8>, PeerError>>) -> (Result<Vec<u8>, RemoteError>, usize) {
        let attempts = replies.len();
        let mut replies = replies.into_iter();
        let mut pauses = 0;
        let outcome = answered(attempts, || replies.next().unwrap(), || pauses += 1);
        (outcome, pauses)
    }

    #[test]
    fn a_question_asked_once_ends_at_once_when_nobody_listens() {
        let (outcome, pauses) = asked(vec![Err(PeerError::Away)]);

        assert!(matches!(outcome, Err(RemoteError::Peer(PeerError::Away))));
        assert_eq!(pauses, 0);
    }

    #[test]
    fn a_question_nobody_heard_is_asked_again_after_a_pause() {
        let restarted = vec![
            Err(PeerError::Away),
            Err(PeerError::Away),
            Ok(b"done".to_vec()),
        ];

        let (outcome, pauses) = asked(restarted);

        assert_eq!(outcome.unwrap(), b"done");
        assert_eq!(pauses, 2);
    }

    #[test]
    fn a_question_heard_without_an_answer_stays_unconfirmed_once_nobody_listens() {
        let stopped = vec![
            Err(PeerError::Unconfirmed),
            Err(PeerError::Away),
            Err(PeerError::Away),
        ];

        let (outcome, pauses) = asked(stopped);

        assert!(matches!(outcome, Err(RemoteError::Unconfirmed)));
        assert_eq!(pauses, 1);
    }
}
