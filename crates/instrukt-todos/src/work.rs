//! The work context: the local-leading work record and its GitHub
//! reflection (`docs/project/spec/domain/work.md`).
//!
//! [`Work`] is the one capability: it keeps each project's todos in
//! the state database `~/.instrukt/state/instrukt.db` under a per-computer writer lock,
//! validates every change against the whole record before it commits,
//! reflects committed changes to the project's GitHub repository (issues,
//! native artifact versions, a record envelope comment carrying the
//! committed revision and stamp ledger, the linked pull request), and
//! pulls newer remote revisions in with conditional requests. A write the
//! local record accepted is never undone by a failed reflection.
//!
//! It serves `instrukt todo` (its methods), the runner (`Pickup`,
//! `Claims`, `SessionBindings`, `Reflection`, `TaskFirings`,
//! `AutomaticHolds`, `RetentionPurge`, `WorktreeReclamation`), workflow
//! ([`crate::evidence::WorkEvidence`]) and core ([`WorkExistence`] for
//! `TodoExistence`).

mod _apps;
mod _assignment;
mod _attempts;
mod _board;
mod _checkout;
mod _company_repos;
mod _diff;
mod _envelope;
mod _error;
mod _fleet;
mod _github;
mod _github_error;
mod _github_mentions;
mod _github_stamp;
mod _github_surfaces;
mod _graph;
pub(crate) mod _grounding;
mod _handover;
mod _hosted;
mod _keeper;
mod _mentions;
mod _mentions_db;
mod _model;
mod _native_issue;
mod _offered;
mod _ops;
mod _placement;
pub(crate) mod _ports;
mod _positions;
mod _proposals;
mod _publication;
mod _reclamation;
mod _reflect;
mod _reflection_inbound;
mod _reflection_session;
mod _remote;
mod _session;
mod _stamps;
mod _store;
mod _tasks;
mod _withdrawal;
mod _worktrees;

use std::sync::Arc;

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_runner::interfaces::ProjectRef;
use jiff::Timestamp;

pub use _apps::GitHubAccess;
pub use _assignment::{recorded_assignment, target_identity};
pub use _attempts::{
    AttemptRequest, AttemptResolution, DriverPlacement, NativeAssignment, NativeBinding,
    PriorSession, ReservedAttempt, StoppedChild, WorkspaceEntry, WorkspaceRequest,
};
pub use _checkout::Checkout;
pub(crate) use _checkout::Checkouts;
pub use _diff::DiffLine;
pub(crate) use _envelope::ShownStatus;
pub use _error::WorkError;
pub use _github::{GitHubError, OperationAppError};
pub use _github_stamp::{GitHubCommentStampRequest, GitHubDecisionKind, GitHubReplyOutcome};
pub use _github_surfaces::{
    CollaboratorRole, CommentKey, CommentWriter, ConditionalList, FetchedComment, RepoPermission,
    ThreadRef,
};
pub use _handover::publish;
pub use _mentions_db::MentionCursor;
pub use _model::{
    AddressError, Artifact, Attempt, Binding, Claim, Delivery, ReleasedHold, Removal, TodoAddress,
    TodoId, TodoRecord, TodoRef, Version,
};
pub use _ops::{
    CreateRequest, ListEntry, ListPhase, Listing, ManualHold, Outcome, PrerequisiteView,
    RecordedWork, Selection, ShownTodo, StampOptions, TodoView, UpdateReport, UpdateRequest,
};
pub use _placement::{ChosenPlace, Placement, RemoteCommand, Stay};
pub use _ports::WorkExistence;
pub(crate) use _ports::waits_on_person;
pub use _remote::{
    CommitAuthor, RemoteCommands, RemoteError, RemoteOperation, RemoteReply, RemoteRequest, send,
};
pub use _session::{PendingReason, ReflectionStatus, describe};
pub use _stamps::StampRequest;

/// The clock work reads, injected by the composition root.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// The work record of this computer.
pub struct Work {
    github: Arc<GitHubAccess>,
    pub(crate) screening_gate: instrukt_outside::Gate,
    home: Home,
    env: Env,
    clock: Clock,
    runtimes: instrukt_runtime::RuntimeRegistry,
    /// The command of another computer's session this record is used for.
    remote: Option<RemoteCommand>,
}

impl Work {
    /// Work over `home`, reading credentials and the caller's session from
    /// `env`, time from `clock`, and runtime adapters from `runtimes`.
    pub fn new(
        home: Home,
        env: Env,
        clock: Clock,
        runtimes: instrukt_runtime::RuntimeRegistry,
    ) -> Self {
        let github = Arc::new(GitHubAccess::new(home.clone()));
        let gate_clock = Arc::clone(&clock);
        let screening_gate = instrukt_outside::Gate::new(
            gate_clock,
            Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        );
        Self {
            home,
            env,
            clock,
            github,
            screening_gate,
            runtimes,
            remote: None,
        }
    }

    pub fn with_github(mut self, github: Arc<GitHubAccess>) -> Self {
        self.github = github;
        self
    }

    /// Injects the host-lifetime screening gate so mention screening shares
    /// endpoint cooldowns with other screening consumers in the same process.
    pub fn with_screening_gate(mut self, gate: instrukt_outside::Gate) -> Self {
        self.screening_gate = gate;
        self
    }

    /// The project rooted at `root`, as its project layer names it.
    pub fn project_at(&self, root: &std::path::Path) -> Result<ProjectRef, WorkError> {
        let config = Configuration::load(&self.home, Some(root))?;
        let slug = config.project()?.ok_or(WorkError::NoProject)?;
        Ok(ProjectRef {
            slug,
            root: root.to_path_buf(),
        })
    }

    pub(crate) fn home(&self) -> &Home {
        &self.home
    }

    pub(crate) fn github_access(&self) -> Arc<GitHubAccess> {
        Arc::clone(&self.github)
    }

    pub(crate) fn env(&self) -> &Env {
        &self.env
    }

    pub(crate) fn runtimes(&self) -> &instrukt_runtime::RuntimeRegistry {
        &self.runtimes
    }

    /// The session that acts: the one a command from elsewhere names, else
    /// the caller here.
    pub(crate) fn acting(&self, config: &Configuration) -> Result<Option<SessionRef>, WorkError> {
        match &self.remote {
            Some(command) => Ok(command.session.clone()),
            None => Ok(config.caller(&self.env)?),
        }
    }

    pub(crate) fn remote(&self) -> Option<&RemoteCommand> {
        self.remote.as_ref()
    }

    /// Where the facts of the caller's checkout come from.
    pub(crate) fn checkouts(&self) -> Checkouts<'_> {
        self.remote.as_ref().map_or(Checkouts::Here, |command| {
            Checkouts::Sent(command.checkout.as_ref())
        })
    }

    pub(crate) fn now(&self) -> Timestamp {
        (self.clock)()
    }
}

pub mod intake;
pub mod review;
pub mod suppressions;
