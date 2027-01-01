//! The interfaces the runner declares for work and workflow
//! (`docs/project/spec/domain/runner.md`, "Context map position";
//! `docs/project/design/architecture/overview.md`, "Modules and crates").
//!
//! Todo dispatch reads work and workflow only through these traits, which
//! preserves `instrukt-todos` → `instrukt-runner` → `instrukt-core`. Work's
//! command contract covers every runner mutation; work owns their
//! validation and persistence.
//!
//! | Trait | Spec it serves | Implemented by | Used by |
//! | --- | --- | --- | --- |
//! | [`Pickup`] | `work-dispatch` "Todo pickup", `task-timing` | work (`instrukt_todos::work`) | runner dispatch |
//! | [`Claims`] | `work-dispatch` "Execution contract" | work | runner dispatch; workflow's `todo work` |
//! | [`SessionBindings`] | `session-continuity` "Identity and reuse" | work | runner dispatch and sessions facade |
//! | [`Reflection`] | `work-dispatch` "Execution contract", `github-record` | work | runner tick |
//! | [`TaskFirings`] | `task-timing` "Task and schedule" | work | runner task timing |
//! | [`AutomaticHolds`] | `dependencies-and-holds` "Session bindings, claims and holds" | work | runner dispatch and anomalies |
//! | [`RetentionPurge`] | `todos` "Parking, withdrawal and delivery" | work | runner tick |
//! | [`OpenWorkSessions`] | `thread-retention` "Threads that are kept" | work | runner thread retention |
//! | [`FleetRecord`] | `fleet-attention` "Attention episodes", "Raised conditions" | work | runner executions, dispatch and raise |
//! | [`WorkflowAssignments`] | `workflow` "Published contracts", `work-dispatch` "Todo pickup" | workflow (`instrukt_todos::workflow`) | runner dispatch |
//! | [`EvaluationAnswers`] | `runner` "Fleet query and membership", `eval-report` "Computers in a report" | work (`instrukt_todos::eval`) | runner evaluation responder and tick |
//!
//! The CLI wires them into [`RunnerWiring`] (`crates/instrukt-cli/src/
//! wiring.rs`); the runner checks `modules.todos` per project before using
//! them, except [`OpenWorkSessions`], which thread retention asks for every
//! registered project whatever its switches, and [`EvaluationAnswers`],
//! which answers wherever a cluster connection is configured. The event-log
//! append work's finalize-ready stamp uses is the other direction: the
//! runner implements [`crate::events::EventLog`] and the CLI hands it to
//! work.

mod _conversation_intake;
pub use _conversation_intake::{
    AcceptedConversationSubmission, ConversationHttpRequest, ConversationIngressRequest,
    ConversationIntake, ConversationIntakeError, ConversationVerifyOutcome,
};

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoId, TodoSlug};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

pub use crate::_task_interfaces::{
    ActiveSessionBinding, ActiveTaskBinding, CatchUp, CronExpr, Firing, OutstandingTaskRun,
    ReservedTaskRun, ScheduleError, TaskFirings, TaskOccurrenceStanding, TaskOutcome,
    TaskPreparerStatus, TaskRunAuthorization, TaskRunReservationRequest, TaskSchedule, TaskTiming,
    TaskTimingBasis, TodoStatus,
};

/// A project the runner considers: its slug and checkout path, as recorded
/// in publication state (`work-dispatch`, "Execution contract").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRef {
    pub slug: ProjectSlug,
    /// The project's primary worktree.
    pub root: PathBuf,
}

/// A todo's kind: the work category selecting its preparation and
/// completion path (`work` domain, "Kind"; `todos`, "Kinds"). The
/// `runner.autostart` map is keyed by these names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoKind {
    Feature,
    Change,
    Bug,
    Task,
}

impl TodoKind {
    pub const ALL: [TodoKind; 4] = [
        TodoKind::Feature,
        TodoKind::Change,
        TodoKind::Bug,
        TodoKind::Task,
    ];

    /// The kind's name: `feature`, `change`, `bug`, `task`.
    pub fn as_str(self) -> &'static str {
        match self {
            TodoKind::Feature => "feature",
            TodoKind::Change => "change",
            TodoKind::Bug => "bug",
            TodoKind::Task => "task",
        }
    }
}

impl std::fmt::Display for TodoKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A name that is not one of the four kinds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown kind `{0}`: expected feature, change, bug or task")]
pub struct UnknownKind(pub String);

impl FromStr for TodoKind {
    type Err = UnknownKind;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        TodoKind::ALL
            .into_iter()
            .find(|kind| kind.as_str() == s)
            .ok_or_else(|| UnknownKind(s.to_owned()))
    }
}

/// A work interface call failed. Work's refusals name their door, as the
/// work specs give it.
#[derive(Debug, thiserror::Error)]
pub enum WorkInterfaceError {
    /// The project has no live todo with this slug.
    #[error("{project} has no todo `{todo}`")]
    UnknownTodo {
        project: ProjectSlug,
        todo: TodoSlug,
    },
    /// Work refused the write for a reason its contract states (a hold,
    /// a delivered item, an invalid resulting record).
    #[error("{reason}")]
    Refused { reason: String },
    /// The local work record could not be read or written.
    #[error("work record: {message}")]
    Store { message: String },
}

// ---------------------------------------------------------------------
// Pickup
// ---------------------------------------------------------------------

/// One todo work offers for pickup (`work-dispatch`, "Todo pickup").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickupCandidate {
    pub todo: TodoSlug,
    pub kind: TodoKind,
    /// A task's schedule and its last firing; `None` for other kinds and
    /// for a task without a schedule.
    pub timing: Option<TaskTiming>,
    /// The runner's own claim on this computer already holds the todo and
    /// no session is bound to it yet: a claim recorded by an earlier tick
    /// whose dispatch did not start. Claiming it again answers
    /// `AlreadyHeld`, and dispatch goes on.
    pub claimed_here: bool,
}

/// Minimal local summary of an active, unheld, non-withdrawing todo, used by
/// runner to derive per-todo mention standing and verify delivery targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTodoSummary {
    pub id: String,
    pub slug: TodoSlug,
    pub claimed_session: Option<SessionRef>,
    /// This computer holds the todo's claim, whether or not its session is
    /// recorded yet.
    pub claimed_here: bool,
}

/// Which todos work offers for pickup.
pub trait Pickup: Send + Sync {
    /// The project's todos of the given kinds that the record admits for
    /// pickup, in work's readiness and dependency order: active (not
    /// iceboxed, not a structural holder, not delivered or removed), no
    /// dispatch hold, no execution claim held. Lane readiness (which flow
    /// is owed and whether prerequisites satisfy it) is workflow's, through
    /// [`WorkflowAssignments`]. Serves `work-dispatch`, "Todo pickup", and
    /// `dependencies-and-holds`, "Prerequisites". Reads only this
    /// computer's record of the project; nothing is read from GitHub.
    fn pickup_candidates(
        &self,
        project: &ProjectRef,
        kinds: &[TodoKind],
    ) -> Result<Vec<PickupCandidate>, WorkInterfaceError>;

    /// Every active, unheld, non-withdrawing todo of `project` (whether
    /// claimed or unclaimed) so runner can build `MentionStandingMap` and
    /// re-verify live target state before handing over a GitHub mention.
    fn active_unheld_todos(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<ActiveTodoSummary>, WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Claims
// ---------------------------------------------------------------------

/// Who records an execution claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claimant {
    /// The runner on automatic dispatch, before any session starts.
    Runner,
    /// A session picking the todo up deliberately with
    /// `instrukt todo work`.
    Session(SessionRef),
}

/// The outcome of recording an execution claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimOutcome {
    /// The claim is recorded in this computer's record: this computer holds
    /// it, whether or not GitHub answered its reflection.
    Claimed,
    /// The claimant already held it; nothing changed.
    AlreadyHeld,
    /// Another holder on this computer holds the claim; leave the item.
    ClaimedElsewhere,
}

/// Recording the item-level execution claim (`work-dispatch`, "Execution
/// contract"; `dependencies-and-holds`, "Session bindings, claims and
/// holds"). Release is `instrukt todo update <slug> --unclaim`, the
/// session's own command, not a runner write.
pub trait Claims: Send + Sync {
    /// Records the claim on `todo` for `claimant` in this computer's record,
    /// marking reflection pending; the runner's reflection pass reflects it.
    fn record_claim(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        claimant: &Claimant,
    ) -> Result<ClaimOutcome, WorkInterfaceError>;

    /// Releases `claimant`'s claim on `todo` locally, marking reflection
    /// pending (`work-dispatch`, "Agent selection": an exhausted agent order
    /// releases the runner's own claim). Only the holder on this computer
    /// may release; any other claimant is refused.
    fn release_claim(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        claimant: &Claimant,
    ) -> Result<(), WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Session bindings
// ---------------------------------------------------------------------

/// A started session recorded per todo and role: its runtime and
/// runtime-native id, and the worktree path the runtime returned, retained
/// after the session ends (`work` domain, "Todo" aggregate;
/// `session-continuity`, "Runtime worktree binding").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionBinding {
    /// Work-owned native placement title; automatic starts retain theirs with the runner request.
    pub title: Option<String>,
    pub key: String,
    pub session: SessionRef,
    pub worktree: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentKind {
    #[default]
    Unspecified,
    Driver,
    Task,
    Workspace,
    Child,
}

pub enum DispatchReservation {
    Existing(SessionBinding),
    Start {
        key: String,

        worktree: Option<crate::runtime::WorktreeRequest>,
    },
}

pub struct AcceptedDispatch {
    pub role: RoleName,
    pub key: String,
    pub binding: SessionBinding,
}

/// The work binding of a session, as work reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOwner {
    pub key: String,
    pub project: ProjectSlug,
    pub worktree: Option<std::path::PathBuf>,
}

/// A session instrukt runs for a role, and the home it runs that role in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleSession {
    pub session: SessionRef,
    pub role: RoleName,
    pub home: crate::standing::BindingHome,
}

/// Reading and writing per-todo, per-role session bindings
/// (`session-continuity`, "Identity and reuse"). Reuse is a lookup of the
/// binding followed by `alive`; brief similarity is not identity.
pub trait SessionBindings: Send + Sync {
    /// Retire a freshly reserved assignment after selection exhausted before runtime I/O.
    fn release_unstarted(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        key: &str,
    ) -> Result<(), WorkInterfaceError>;

    /// Allocate and retain the assignment before any runtime command.
    fn reserve_dispatch(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        role: &RoleName,
        lane: &Lane,
    ) -> Result<DispatchReservation, WorkInterfaceError>;
    /// The binding recorded for `todo` and `role`, if any.
    fn session_binding(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        role: &RoleName,
    ) -> Result<Option<SessionBinding>, WorkInterfaceError>;

    /// The unreleased per-role binding work holds for `session`, if any:
    /// its key, its todo's project and the worktree it recorded.
    fn session_owner(
        &self,
        session: &SessionRef,
    ) -> Result<Option<SessionOwner>, WorkInterfaceError>;

    /// The sessions the runner drives open todos with: each todo's current
    /// session per role, a released one included because it is resumed, and
    /// the session that prepared a task and runs its occurrences. A worker a
    /// session delegated to is not among them.
    fn role_sessions(&self) -> Result<Vec<RoleSession>, WorkInterfaceError>;

    /// Check that work still owns the stopped assignment before starting a replacement.
    fn check_dispatch_replacement(
        &self,
        project: &ProjectRef,
        key: &str,
        stopped: &SessionRef,
    ) -> Result<(), WorkInterfaceError>;

    /// Commit an operator-confirmed replacement and its runtime acceptance
    /// together with the current work binding and claim.
    fn replace_dispatch(
        &self,
        project: &ProjectRef,
        binding: &SessionBinding,
        stopped: &SessionRef,
        accept_runtime: &mut dyn FnMut(
            &instrukt_core::state_db::rusqlite::Transaction<'_>,
        ) -> Result<(), crate::state::StateError>,
    ) -> Result<(), WorkInterfaceError>;

    /// Commit the accepted assignment and optional occurrence stamp together.
    fn record_dispatch(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        dispatch: &AcceptedDispatch,
    ) -> Result<(), WorkInterfaceError>;

    /// Reserve a task occurrence for its resolved preparing session under the
    /// runner's unassigned claim, rechecking current approval, prerequisites,
    /// holds, and claim integrity inside the committing work session.
    fn reserve_task_run(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        request: &TaskRunReservationRequest,
    ) -> Result<ReservedTaskRun, WorkInterfaceError>;

    /// Retire a proven-unsent task reservation (no `TaskFiringStarted` recorded
    /// and still holding only the runner's unassigned claim), returning `true`
    /// when none is outstanding under `key` any more: retired now, released
    /// before, or ended with its todo. `false` keeps one that started.
    fn cancel_unsent_task_run(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        key: &str,
        reason: &str,
    ) -> Result<bool, WorkInterfaceError>;

    /// Active, claimed, unreleased task-run bindings in `project` whose
    /// execution watches may need reconstruction after interruption.
    fn active_task_bindings(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<ActiveTaskBinding>, WorkInterfaceError>;

    /// The latest unreleased binding work holds for `(project, todo, session)`,
    /// with its semantic key and typed assignment kind.
    fn active_session_binding(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        session: &SessionRef,
    ) -> Result<Option<ActiveSessionBinding>, WorkInterfaceError>;

    /// Whether work holds any governed ownership over `session` (current or
    /// historical `session_bindings` for drivers, workers, child attempts, or
    /// task occurrences; `todos.claim_session`; or direct `task-plan` preparer
    /// ownership on a non-terminal task). Unrelated todo creators (`created_by`)
    /// are not governed by work.
    fn owns_session(&self, session: &SessionRef) -> Result<bool, WorkInterfaceError>;

    /// Which computer keeps `project`'s todo list (`Here` or `At(home)`).
    fn project_keeper(
        &self,
        project: &ProjectSlug,
    ) -> Result<instrukt_core::todo_lists::Keeper, WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Reflection
// ---------------------------------------------------------------------

/// Whether GitHub answered during a reflection pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubReach {
    Reachable,
    Unreachable,
    /// The provider deferred requests until the given time.
    RateLimited {
        until: Option<Timestamp>,
    },
}

/// What one reflection pass left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflectionReport {
    pub reach: GitHubReach,
    /// Local items whose writes still await reflection.
    pub pending: Vec<TodoSlug>,
}

/// Standing of one active unheld todo for GitHub mention admission, supplied
/// by the runner from `workflow` standing, `runner.autostart`, and live
/// orchestrator bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionStanding {
    /// Active, unheld, and in its orchestrator's hands (claimed, waiting for
    /// human approval, or eligible for automatic pickup on this tick).
    OrchestratorAvailable,
    /// Blocked on one or more undelivered prerequisites.
    WaitingOnPrerequisites(Vec<TodoSlug>),
    /// Active and unheld, but withheld from automatic pickup by
    /// `runner.autostart` with no orchestrator yet.
    NotStartedYet { kind: TodoKind },
    /// Approved task whose execution is owned by its preparing session (`Lane::TaskRun`).
    ApprovedTask,
    /// Finalized (`--finalize-ready`) awaiting integration.
    Finalized,
}

/// Per-todo mention standing passed into [`ReflectionPass::pull_inbound`].
pub type MentionStandingMap = std::collections::BTreeMap<TodoSlug, MentionStanding>;

/// One prior comment entry inside a separated `[Instrukt GitHub Context]`
/// envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitHubContextEntry {
    Comment {
        comment_key: String,
        comment_url: String,
        speaker: String,
        is_instrukt: bool,
        created_at: String,
        body: String,
    },
    Withheld {
        comment_key: String,
        comment_url: String,
        author_login: String,
    },
}

/// Bounded context-only conversation window accompanying an admitted GitHub
/// mention.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubContextEnvelope {
    pub omitted_count: usize,
    pub entries: Vec<GitHubContextEntry>,
}

/// An admitted, post-strip, post-screen GitHub mention ready for runner
/// handover into `runtime_inputs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingGitHubMention {
    pub todo_id: String,
    pub todo_slug: TodoSlug,
    pub target_label: String,
    pub comment_key: String,
    pub comment_url: String,
    pub author_login: String,
    pub writers: Vec<String>,
    pub owners_only: bool,
    pub comment_created_at: String,
    /// Pre-sort effective timestamp used for monotonic surface cursor
    /// progression (`updated_at` / `max(submitted_at, updatedAt)`).
    pub effective_at: String,
    pub stripped_body: String,
    pub context: Option<GitHubContextEnvelope>,
    pub thread_key: String,
    pub target_number: u64,
    pub surface_kind: String,
}

/// Whether runner newly enqueued a waking mention into `runtime_inputs` or
/// short-circuited because a non-failed row already existed (`F-4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoverDisposition {
    /// Newly retained in `runtime_inputs`; advances both `surface:<kind>` and
    /// `thread:<thread_key>`.
    Enqueued,
    /// Already present in `runtime_inputs` (`state != 'failed' OR accepted_at IS NOT NULL OR entered_run IS NOT NULL`); advances ONLY
    /// `surface:<kind>` and never mutates `thread:<thread_key>`.
    AlreadyEnqueued,
}

/// Confirmation passed back to [`ReflectionPass::confirm_mention_handovers`]
/// after the runner processes a pending waking mention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmedMentionHandover {
    pub todo_id: String,
    pub comment_key: String,
    pub target_number: u64,
    pub thread_key: String,
    pub comment_created_at: String,
    pub effective_at: String,
    pub surface_kind: String,
    pub disposition: HandoverDisposition,
}

/// Coordinates-only pull-request co-review wake handed to the runner for
/// event emission. Never carries raw GitHub comment text (`review-conversation`,
/// What reaches the reviewer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCoreviewWake {
    pub pull_request: u64,
    pub head: instrukt_core::ids::CommitSha,
    pub base: instrukt_core::ids::CommitSha,
    pub todo_slug: Option<TodoSlug>,
    pub comment_key: String,
    pub surface_kind: crate::events::CoreviewSurface,
    pub thread_key: String,
    pub diff_path: Option<String>,
    pub diff_line: Option<u64>,
    pub target_reviewer: SessionRef,
}

/// Confirmed co-review wake key passed back after runner logs the event.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConfirmedCoreviewWake {
    pub pull_request: u64,
    pub surface_kind: crate::events::CoreviewSurface,
    pub comment_key: String,
}

/// Which reflected GitHub issues/PRs an inbound reflection pass should inspect
/// (`github-record`, Reading GitHub).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReflectionScope {
    /// Safety sweep: inspect every live reflected todo in the project.
    Sweep,
    /// Between sweeps: inspect only live reflected todos whose issue or pull
    /// request number is named here.
    Notices(std::collections::BTreeSet<u64>),
}

/// What one tick's inbound reflection pass discovered on GitHub.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InboundPull {
    pub mentions: Vec<PendingGitHubMention>,
    pub coreview: Vec<PendingCoreviewWake>,
    /// True when the inbound pull could not complete (e.g. `reflection.lock`
    /// busy or GitHub unreachable/rate-limited) so the caller should retain
    /// any noticed issue/PR numbers for retry on the next round.
    pub incomplete: bool,
}

/// One tick's reflection pass (`work-dispatch`, `github-record`, `github-apps`):
/// inbound reads before pickup and outbound reflection after, preserving pass
/// credentials and command-wide failure state without holding `reflection.lock`
/// across pickup.
pub trait ReflectionPass {
    fn pull_inbound(
        &mut self,
        standing: &MentionStandingMap,
        scope: &ReflectionScope,
    ) -> Result<InboundPull, WorkInterfaceError>;
    fn confirm_mention_handovers(
        &mut self,
        confirmed: &[ConfirmedMentionHandover],
    ) -> Result<(), WorkInterfaceError>;
    fn confirm_coreview_handovers(
        &mut self,
        confirmed: &[ConfirmedCoreviewWake],
    ) -> Result<(), WorkInterfaceError>;
    fn sync_reflection(self: Box<Self>) -> Result<ReflectionReport, WorkInterfaceError>;
}

/// Outcome of re-checking a retained GitHub mention's current text and
/// writer-rule admission against GitHub right before directing the agent
/// (`github-record`, Edits and deletions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshedMention {
    /// Comment still exists, still mentions the todo's author handle after
    /// HTML-comment stripping, and every current writer is an admitted
    /// non-bot collaborator with write/admin access.
    Admitted {
        comment_url: String,
        writers: Vec<String>,
        owners_only: bool,
        stripped_body: String,
    },
    /// Comment was deleted, the mention was removed, or a disallowed/deleted
    /// writer edited it; close without directing the agent.
    Withdrawn { reason: String },
    /// Transient GitHub or credential error; keep queued without falling back
    /// to stale text.
    Deferred { reason: String },
}

/// The tick's reflection pass factory (`work-dispatch`, `github-record`).
pub trait Reflection: Send + Sync {
    fn begin_pass<'a>(
        &'a self,
        project: &ProjectRef,
    ) -> Result<Box<dyn ReflectionPass + 'a>, WorkInterfaceError>;

    /// Live-fetches `comment_key` for `todo_id` outside all database locks,
    /// strips HTML comments, confirms the author handle is still mentioned,
    /// and re-evaluates the complete writer set (author + every editor).
    fn refresh_mention(
        &self,
        project: &ProjectRef,
        todo_id: &str,
        comment_key: &str,
        now: Timestamp,
    ) -> Result<RefreshedMention, WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Task timing (re-exported from `crate::_task_interfaces`)
// ---------------------------------------------------------------------

// ---------------------------------------------------------------------
// Automatic holds
// ---------------------------------------------------------------------

/// The cause an automatic hold records (`dependencies-and-holds`, "Session
/// bindings, claims and holds": "An automatic hold records the cause that
/// produced it, such as a failed task").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldCause {
    /// A task execution failed.
    TaskFailed {
        reason: String,
        occurrence: Timestamp,
        session: Option<SessionRef>,
    },
    /// An anomaly the runner raised for this todo.
    Anomaly { reason: String },
}

/// Pausing automatic pickup with an attributed cause.
pub trait AutomaticHolds: Send + Sync {
    /// Sets an automatic dispatch hold on `todo` with `cause`. A hold
    /// pauses future automatic pickup; it terminates nothing running.
    /// A failed firing's notification record commits with its hold in
    /// one state-database transaction, before reflection to GitHub.
    fn set_automatic_hold(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        cause: &HoldCause,
    ) -> Result<(), WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Fleet record
// ---------------------------------------------------------------------

/// What fleet attention reads of a project's active work, inside the
/// caller's write transaction (`fleet-attention`, "Attention episodes",
/// "Raised conditions").
pub trait FleetRecord: Send + Sync {
    /// Whether `project` has an active todo on this computer that is unheld
    /// and not a structural holder.
    fn runnable_remains(
        &self,
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        project: &ProjectSlug,
    ) -> Result<bool, WorkInterfaceError>;

    /// Whether `todo` is active work of `project` on this computer.
    fn active_todo(
        &self,
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        project: &ProjectSlug,
        todo: &TodoSlug,
    ) -> Result<bool, WorkInterfaceError>;

    /// Whether `project` has at least one active todo carrying an unreleased
    /// manual dispatch hold on this computer.
    fn has_manual_hold(
        &self,
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        project: &ProjectSlug,
    ) -> Result<bool, WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Retention purge
// ---------------------------------------------------------------------

/// Purging removed work whose recovery window expired (`todos`, "Parking,
/// withdrawal and delivery": "The next runner tick or todo command after
/// the window expires purges the retained local record").
pub trait RetentionPurge: Send + Sync {
    /// Purges the project's retained local records whose seven-day window
    /// has expired; returns the purged slugs.
    fn purge_expired(&self, project: &ProjectRef) -> Result<Vec<TodoSlug>, WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Thread retention
// ---------------------------------------------------------------------

/// Work's answer for thread retention (`work` domain, "Work → runner (thread
/// retention)"). Work owns which outcomes are terminal; the runner keeps the
/// threads of the sessions it names.
pub trait OpenWorkSessions: Send + Sync {
    /// The native sessions work associates with `project`'s todos that have
    /// not reached a terminal outcome, delivered or withdrawn: every session
    /// their bindings hold, whatever the state of each role attempt, and
    /// each one's execution-claim and recorded creator session. Answered from the local record,
    /// with no provider call and no write; none when there is no record.
    fn open_work_sessions(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<SessionRef>, WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Worktree reclamation
// ---------------------------------------------------------------------

/// Who asks for a section of the work record in which no role attempt
/// opens on a todo's worktree, and what admits it there
/// (`worktree-reclamation`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionAdmission {
    /// The runner: admitted while no role attempt is open on the worktree
    /// and the record is still at the revision the runner observed before
    /// its git checks.
    Runner { revision: u64 },
    /// A session the todo's assignment binds: admitted unless another
    /// session holds the worktree.
    Session(SessionRef),
}

/// A session that holds a todo's worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeHolder {
    /// A role attempt open on the worktree.
    Attempt {
        role: RoleName,
        attempt: u64,
        session: Option<SessionRef>,
    },
    /// The todo's execution claim, with no role attempt open.
    Claim { session: Option<SessionRef> },
}

impl std::fmt::Display for WorktreeHolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let by = |session: &Option<SessionRef>| {
            session
                .as_ref()
                .map_or_else(|| "no recorded session".to_owned(), ToString::to_string)
        };
        match self {
            Self::Attempt {
                role,
                attempt,
                session,
            } => write!(f, "the role attempt {role}/{attempt} ({})", by(session)),
            Self::Claim { session } => write!(f, "the execution claim ({})", by(session)),
        }
    }
}

/// What asking for an attempt-free section came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionOutcome {
    /// The action ran inside the section.
    Ran,
    /// The worktree is held, so the action did not run.
    Held(WorktreeHolder),
    /// The record changed after the revision the runner observed, so the
    /// action did not run.
    RecordChanged,
    /// The project's record holds no todo with that identity.
    NotRecorded,
}

/// A working resource of a delivered todo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveredResource {
    Worktree(PathBuf),
    LocalBranch(String),
    OriginBranch(String),
}

impl std::fmt::Display for DeliveredResource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Worktree(path) => write!(f, "the worktree {}", path.display()),
            Self::LocalBranch(name) => write!(f, "the local branch {name}"),
            Self::OriginBranch(name) => write!(f, "the branch {name} on origin"),
        }
    }
}

/// Structured cause for a delivered todo resource kept during release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveredKeepKind {
    Uncommitted,
    Locked,
    OpenAttempt,
    NotOurs,
    BranchCheckedOut,
    BranchAdvanced,
    TransientFailure,
}

/// A delivered todo resource kept during release, with its closed cause kind
/// and human-readable detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredKept {
    pub kind: DeliveredKeepKind,
    pub detail: String,
}

impl std::fmt::Display for DeliveredKept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

/// What a delivered release did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveredRelease {
    /// Another delivered release runs on this computer: nothing was done
    /// and the cleanup stays owed.
    Busy,
    /// What was released, and what stays with its structured cause.
    Done {
        released: Vec<DeliveredResource>,
        kept: Vec<(DeliveredResource, DeliveredKept)>,
    },
}

/// Work's part in worktree reclamation (`work` domain, "Work → runner
/// (worktree reclamation)"): a section in which no role attempt opens, and
/// the release of a delivered todo's worktree and work branch.
pub trait WorktreeReclamation: Send + Sync {
    /// Runs `action` inside one write transaction of the work record, under
    /// the writer lock, in which no role attempt opens on `todo`'s
    /// worktree, when `admission` admits it; the section writes nothing,
    /// and `action` is all it holds the lock for.
    fn attempt_free(
        &self,
        project: &ProjectRef,
        todo: &TodoId,
        admission: &SectionAdmission,
        action: &mut dyn FnMut(),
    ) -> Result<SectionOutcome, WorkInterfaceError>;

    /// Releases what workflow attributes to the delivered todo `delivered`
    /// on this computer, and nothing else: its worktree, then its work
    /// branch locally and on origin (`todos`, "Parking, withdrawal and
    /// delivery"). A worktree or branch workflow attributes to a live todo
    /// is not among them.
    fn release_delivered(
        &self,
        project: &ProjectRef,
        delivered: &TodoWorktree,
    ) -> Result<DeliveredRelease, WorkInterfaceError>;

    /// Whether `project`'s work record on this computer holds the todo
    /// `todo`.
    fn holds(&self, project: &ProjectRef, todo: &TodoId) -> Result<bool, WorkInterfaceError>;
}

// ---------------------------------------------------------------------
// Workflow
// ---------------------------------------------------------------------

/// A workflow interface call failed.
#[derive(Debug, thiserror::Error)]
pub enum WorkflowInterfaceError {
    /// The selected flavor could not be loaded from the published domain.
    #[error("workflow flavor: {message}")]
    Flavor { message: String },
    /// Observing the repository or facts failed.
    #[error("workflow observation for `{todo}`: {message}")]
    Observation { todo: TodoSlug, message: String },
    /// Reading what git lists of a project's worktrees and branches failed.
    #[error("git's worktrees and branches of {project}: {message}")]
    Listing {
        project: ProjectSlug,
        message: String,
    },
    /// The work record could not supply the evidence.
    #[error(transparent)]
    Work(#[from] WorkInterfaceError),
}

/// The dispatch lane for a todo (`work-dispatch`, "Todo pickup").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    /// Unified todo driver lane (`todo-owner`).
    Work,
    /// An authorized task ready to wake its preparing session when due
    /// (`task-timing`, "Task and schedule").
    TaskRun,
}

/// Identity of the currently human-approved `task-plan` version
/// (`workflow` domain, "Published contracts").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedTaskPlan {
    pub digest: String,
    pub sequence: u64,
}

/// Workflow's current dispatch assignment for a todo, derived from current
/// facts (`workflow` domain, "Published contracts").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub lane: Lane,
    /// The flavor's orchestrator role for `Lane::Work`; `None` for
    /// [`Lane::TaskRun`].
    pub orchestrator: Option<RoleName>,
    /// The currently authorized `task-plan` version for [`Lane::TaskRun`];
    /// `None` for other lanes.
    pub authorized_task_plan: Option<AuthorizedTaskPlan>,
    /// A factual progress fingerprint over record & workspace state, used by
    /// the runner to detect whether a dispatched session made progress.
    pub state: String,
    /// The session holding the todo's execution claim, relayed from work;
    /// `None` while no session holds it.
    pub holder: Option<SessionRef>,
    /// Whether the todo currently carries any dispatch hold (waiting on a
    /// person or on a condition), relayed from work.
    pub held: bool,
    /// Whether the todo waits on a person (a hold waiting on a person, or an
    /// approval gate that waits for a human), as work decides it.
    pub waits_on_person: bool,
    /// Whether a role attempt of the todo is live: a workspace or child
    /// attempt neither released nor declared not started. The claim
    /// holder's own driver or task binding is not one.
    pub role_attempt_live: bool,
    /// The lifecycle phase this assignment belongs to (`prep` or `work`),
    /// derived from recorded evidence (`work-dispatch`, "Todo pickup").
    pub autostart_phase: instrukt_core::config::AutostartPhase,
    /// Whether an automatic build-entry hold has been explicitly released for
    /// the current preparation evidence.
    pub work_gate_released: bool,
}

/// Workflow's derived standing of an active, unheld todo for GitHub mention
/// admission (`workflow` domain).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowMentionStanding {
    /// Active, unheld, and in its orchestrator's hands (either claimed or
    /// unclaimed while waiting on a human approval gate).
    InOrchestratorHands { waiting_for_human_approval: bool },
    /// Blocked on one or more undelivered prerequisites.
    BlockedOnPrerequisites { unmet: Vec<TodoSlug> },
    /// Approved task whose execution is owned by its preparing session.
    ApprovedTask,
    /// Finalized (`--finalize-ready`) awaiting integration.
    FinalizedAwaitingIntegration,
    /// Active, unheld, unclaimed, and eligible for initial automatic pickup
    /// subject to `runner.autostart`.
    AwaitingInitialPickup {
        phase: instrukt_core::config::AutostartPhase,
        kind: TodoKind,
        work_gate_released: bool,
    },
}

/// Reading workflow's derived state for dispatch.
pub trait WorkflowAssignments: Send + Sync {
    /// The todo's current assignment, or `None` when no lane is owed: the
    /// todo is not active, it is held while no session holds its claim, a
    /// prerequisite is undelivered, or no claim is held while it waits on
    /// a human approval or on integration of a finalized hand-off. Pure
    /// derivation: it records nothing and appends no event. Serves
    /// `workflow` domain "Published contracts" and `work-dispatch` "Todo
    /// pickup".
    fn assignment(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
    ) -> Result<Option<Assignment>, WorkflowInterfaceError>;

    /// Derives `todo`'s standing for GitHub mention admission from current
    /// facts, or `None` when `todo` is absent, not active, or held.
    fn mention_standing(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
    ) -> Result<Option<WorkflowMentionStanding>, WorkflowInterfaceError>;
}

/// What git still lists on this computer of a delivered todo's working
/// resources: the cleanup it still owes (`delivery-cycle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveredRemains {
    pub worktree: bool,
    pub local_branch: bool,
    pub origin_branch: bool,
}

impl DeliveredRemains {
    /// Whether any of them remains.
    pub fn any(self) -> bool {
        self.worktree || self.local_branch || self.origin_branch
    }
}

/// A todo worktree's standing on this computer, as workflow derives it
/// (`workflow` domain, "Worktree standing").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeStanding {
    /// Its todo's rounds of building, reviewing and fixing are under way.
    UnderWay,
    /// Its todo is parked or held, its candidate waits for integration, or
    /// its work has gone back to preparation.
    Idle,
    /// Its todo is delivered, with what git still lists of it.
    Delivered(DeliveredRemains),
}

/// One todo whose worktree or work branch git lists for a project on this
/// computer, with its standing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoWorktree {
    pub todo: TodoSlug,
    pub identity: TodoId,
    /// The record revision the standing was derived at: advanced by every
    /// accepted change to the todo's record.
    pub revision: u64,
    /// The worktree git lists for it, when it has one.
    pub worktree: Option<PathBuf>,
    /// Its work branch, when its record names one.
    pub branch: Option<String>,
    pub standing: WorktreeStanding,
}

/// Reading workflow's worktree standing for reclamation.
pub trait WorktreeStandings: Send + Sync {
    /// Each todo whose worktree, local work branch or work branch on
    /// `origin` git lists for `project` on this computer, with its standing.
    /// Pure derivation from the work record this computer holds and git:
    /// it records nothing and makes no GitHub request
    /// (`worktree-reclamation`, "Idle worktrees").
    fn worktree_standings(
        &self,
        project: &ProjectRef,
    ) -> Result<Vec<TodoWorktree>, WorkflowInterfaceError>;
}

// ---------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------

/// Work's implementations of the runner-declared work interfaces.
#[derive(Clone)]
pub struct WorkPorts {
    pub pickup: Arc<dyn Pickup>,
    pub claims: Arc<dyn Claims>,
    pub bindings: Arc<dyn SessionBindings>,
    pub reflection: Arc<dyn Reflection>,
    pub firings: Arc<dyn TaskFirings>,
    pub holds: Arc<dyn AutomaticHolds>,
    pub retention: Arc<dyn RetentionPurge>,
    pub reclamation: Arc<dyn WorktreeReclamation>,
    pub open_sessions: Arc<dyn OpenWorkSessions>,
    pub fleet: Arc<dyn FleetRecord>,
    pub placements: Arc<dyn Placements>,
}

impl std::fmt::Debug for WorkPorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkPorts").finish_non_exhaustive()
    }
}

/// Work's answer to another computer's evaluation request
/// (`project/instrukt/spec/feature/work/eval-report`, "Computers in a
/// report"): the request payload in, the answer out, both opaque to the
/// runner, which returns the answer unread. What this computer cannot read
/// becomes a limitation in the answer; only an answer that cannot be encoded
/// fails, and its request is left unanswered.
pub trait EvaluationAnswers: Send + Sync {
    fn answer(&self, request: serde_json::Value) -> Result<serde_json::Value, serde_json::Error>;
}

/// The one other computer a todo's sessions run on. The generation rises
/// with every change of it, so that what an earlier one still sends is told
/// apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoPlacement {
    /// The todo's identity.
    pub todo: String,
    pub computer: instrukt_core::machine::MachineId,
    /// A person chose it, above its limit, room and readiness.
    pub chosen: bool,
    /// Since when it is placed there.
    pub at: Timestamp,
    pub generation: u32,
}

/// What is settled about where a todo runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementStanding {
    /// The other computer it runs on, if it runs on one.
    pub placed: Option<TodoPlacement>,
    /// Nothing of it was started on any computer yet, so that its computer
    /// can still be chosen.
    pub unstarted: bool,
    /// A person chose its computer, this one or the other.
    pub by_person: bool,
}

/// The other computer a todo is to run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenComputer {
    pub computer: instrukt_core::machine::MachineId,
    /// Its name in the runtime.
    pub name: Option<String>,
    /// A person chose it, not the runner.
    pub by_person: bool,
}

/// What an orchestrator that continues a todo needs of work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Continuation {
    /// The key of the assignment it takes over.
    pub key: String,
    pub worktree: crate::runtime::WorktreeRequest,
}

/// Work's record of which todos run on another computer than the one that
/// holds their record, on both sides
/// (`project/instrukt/spec/feature/runner/build-computers`).
pub trait Placements: Send + Sync {
    /// The other computer `todo` runs on, if it runs on one.
    fn placement(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
    ) -> Result<Option<TodoPlacement>, WorkInterfaceError>;

    /// What is settled about the computer of `todo`.
    fn standing(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
    ) -> Result<PlacementStanding, WorkInterfaceError>;

    /// Places `todo` on that computer, whose commands on it are accepted from
    /// here on, and no other's.
    fn place(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        on: &ChosenComputer,
    ) -> Result<TodoPlacement, WorkInterfaceError>;

    /// Keeps that a person chose this computer for `todo`.
    fn choose_here(&self, project: &ProjectRef, todo: &TodoSlug) -> Result<(), WorkInterfaceError>;

    /// Takes `todo` back to this computer.
    fn take_back(&self, project: &ProjectRef, todo: &TodoSlug) -> Result<(), WorkInterfaceError>;

    /// Takes `todo` back from the computer `stopped` ran on, which is away,
    /// for a new orchestrator on this one. From then on what comes from
    /// there changes nothing, and the workers open there count as failed.
    /// The successor starts from the last commits that arrived.
    fn continue_here(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
        stopped: &SessionRef,
    ) -> Result<Continuation, WorkInterfaceError>;

    /// Keeps that `hosted` runs here for its home computer `home`, in place
    /// of an earlier stay.
    fn host(
        &self,
        home: &instrukt_core::machine::MachineId,
        hosted: &HostedTodo,
    ) -> Result<(), WorkInterfaceError>;
}

/// What one of the developer's computers asks another.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerMessage {
    /// A command on a todo recorded there, in work's own form.
    Work(serde_json::Value),
    /// Whether it takes a todo of `project` whose orchestrator is `role`.
    Offer {
        project: ProjectSlug,
        role: RoleName,
        /// The project's repository address, for a build computer that does
        /// not have the code yet. Never carries credentials.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repository: Option<String>,
        /// A person chose that computer: only what makes the work impossible
        /// there is a reason to decline.
        chosen: bool,
    },
    /// That a todo runs there from now on.
    Host(HostedTodo),
    /// Whether it is a build computer.
    Introduce,
    /// That it is the computer whose runtime was just signed in to. Answered
    /// with a list of [`crate::build_computers::proof`].
    Prove,
    /// Whether it is there; any answer says so.
    Reach,
    /// What it has of a project's todos.
    Lists { project: ProjectSlug },
    /// An eligible ad hoc agent turn ended on a build computer for a project
    /// whose home is the receiving computer (`fleet-attention`). The receiving
    /// computer binds `computer` from the vouched sender identity rather than
    /// trusting a claimed value in the payload.
    AdhocTurnEnded(AdhocTurnNotice),
}

/// Addressing facts for an ad hoc agent turn ending forwarded from the
/// observing computer to the project's home computer (`fleet-attention`).
/// Carries addressing coordinates only, never conversation text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AdhocTurnNotice {
    pub project: ProjectSlug,
    /// Native runtime environment identifier on the observing computer, when
    /// known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    /// Human-readable label of the observing computer in its runtime, when
    /// known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_name: Option<String>,
    pub session: SessionRef,
    pub turn: instrukt_core::ids::RunId,
}

/// The project home computer's authoritative response to
/// [`PeerMessage::AdhocTurnEnded`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdhocTurnReply {
    /// New `runner.attention.adhoc_turn_ended` occurrence committed and
    /// announced at home.
    Accepted,
    /// Same `(project, computer, session, turn)` was already logged at home.
    Duplicate,
    /// Home's governed-session records own this session; nothing emitted.
    Governed,
    /// Home cannot settle ownership right now (for example an unbound manual
    /// standing reservation is in flight or a required store was temporarily
    /// unreadable); the observing computer retains the ending for retry.
    Pending,
    /// Home does not serve this project for ad hoc turn-ending attention.
    Refused { reason: String },
}

/// The answer to [`PeerMessage::Lists`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ListStanding {
    /// The name its developer gave it.
    pub name: Option<String>,
    /// Whether it keeps lists for the developer's other computers too. A
    /// build computer keeps its own only, and one that merely receives
    /// events keeps none.
    pub serves: bool,
    pub has: ListPresence,
}

/// What a computer has of one project's todos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListPresence {
    Nothing,
    /// The project with its todos switched on, and no todo of it yet.
    Project,
    Todos,
}

/// A project a build computer is currently fetching or could not fetch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProjectFetchStatus {
    pub project: ProjectSlug,
    #[serde(flatten)]
    pub state: ProjectFetchState,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProjectFetchState {
    Fetching,
    Failed { reason: String },
}

/// The answer to [`PeerMessage::Introduce`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Introduction {
    /// The name its developer gave it.
    pub name: Option<String>,
    pub build_computer: bool,
    /// Always empty, and not read: a computer on an earlier version takes an
    /// answer without this list for none.
    #[serde(default, skip_deserializing)]
    pub projects: [(); 0],
    /// Projects this build computer is fetching or could not fetch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fetches: Vec<ProjectFetchStatus>,
}

/// A todo that runs on a computer which does not hold its record.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HostedTodo {
    pub project: ProjectSlug,
    /// The todo's identity.
    pub todo: String,
    pub slug: TodoSlug,
    /// The placement its commands are given under.
    pub generation: u32,
}

/// The answer to [`PeerMessage::Offer`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Offer {
    Open(Box<OpenOffer>),
    Closed { reason: String },
}

/// Wire sentinel for `OpenOffer.places` when a build computer has no configured
/// `runner.max_active_todos` limit. Fits in both 32-bit and 64-bit `usize` so
/// earlier home computers deserialize `places: usize` cleanly.
pub const UNLIMITED_PLACES: usize = u32::MAX as usize;

/// Where a todo's orchestrator starts on the computer that answers, and what
/// it runs on: accounts are that computer's, so it chooses there.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OpenOffer {
    /// Its name in the runtime.
    pub name: Option<String>,
    pub place: crate::runtime::SessionPlace,
    pub selection: instrukt_core::config::AgentSelection,
    /// Its idle processor capacity, in cores.
    pub idle_cores: f64,
    /// The todos of the project it works on at once, less those of its own
    /// it works on now, or [`UNLIMITED_PLACES`] when no limit is set.
    pub places: usize,
}

/// The answer to [`PeerMessage::Host`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostReply {
    Hosted,
    Refused {
        reason: String,
    },
    /// Not known to be kept; asking again settles it.
    Pending,
}

/// Work's answer to a command on a todo from the computer it runs on
/// (`project/instrukt/spec/feature/work/todos`), as it travels. `None`
/// leaves the command unconfirmed for its sender.
pub trait PeerCommands: Send + Sync {
    fn answer(&self, question: &crate::transport::peers::Question) -> Option<Vec<u8>>;

    /// What this computer has of `project`'s todos; `None` when it cannot
    /// say.
    fn lists(&self, project: &ProjectSlug) -> Option<ListPresence>;
}

/// Exact execution coverage requested from the independent extraction owner.
/// This carries identities and opaque revisions, never execution payloads.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExecutionCoverage {
    pub home: std::path::PathBuf,
    pub source: String,
    pub incarnation: crate::runtime::cold_text::SourceIncarnation,
    pub members: std::collections::BTreeMap<
        instrukt_core::ids::SessionRef,
        crate::runtime::purge::ExecutionRevision,
    >,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionFacts {
    Retained,
    ExaminedEmpty,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BehavioralCompletion {
    Completed {
        coverage: ExecutionCoverage,
        reference: String,
        facts: ExtractionFacts,
    },
    Pending,
    Unavailable,
    Disabled,
    Unsupported,
    Failed {
        detail: String,
    },
}

/// One registered project or company checkout targeted by background
/// runtime-activity capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureTarget {
    pub checkout: PathBuf,
    pub scope: AttributionScope,
}

/// Bounded pass budget for background runtime-activity capture.
#[derive(Debug, Clone, Copy)]
pub struct CaptureBudget {
    pub max_sessions: usize,
    pub deadline: std::time::Instant,
}

/// Outcome of one background runtime-activity capture pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureSummary {
    Completed { sessions: usize, acts: usize },
    Unsupported,
}

/// Read-only owner query plus background capture entry point. Completed means
/// durable, revision-specific work, including an explicit examined-empty
/// result; absence never means completion. `completion` returns within its
/// bounded local inspection and starts no work.
pub trait BehavioralExtraction: Send + Sync {
    fn completion(&self, request: &ExecutionCoverage) -> BehavioralCompletion;

    fn capture(
        &self,
        home: &instrukt_core::home::Home,
        env: &instrukt_core::config::Env,
        runtimes: &crate::runtime::RuntimeRegistry,
        targets: &[CaptureTarget],
        budget: CaptureBudget,
    ) -> Result<CaptureSummary, String>;
}

#[derive(Clone, Default)]
pub enum BehavioralExtractionPort {
    #[default]
    Unavailable,
    Owner(Arc<dyn BehavioralExtraction>),
}
impl BehavioralExtractionPort {
    pub fn completion(&self, request: &ExecutionCoverage) -> BehavioralCompletion {
        match self {
            Self::Unavailable => BehavioralCompletion::Unavailable,
            Self::Owner(owner) => owner.completion(request),
        }
    }

    pub fn capture(
        &self,
        home: &instrukt_core::home::Home,
        env: &instrukt_core::config::Env,
        runtimes: &crate::runtime::RuntimeRegistry,
        targets: &[CaptureTarget],
        budget: CaptureBudget,
    ) -> Result<CaptureSummary, String> {
        match self {
            Self::Unavailable => Ok(CaptureSummary::Unsupported),
            Self::Owner(owner) => owner.capture(home, env, runtimes, targets, budget),
        }
    }
}

/// Work's read-only, lock-free ownership answer for ad-hoc worktree
/// submission and reclamation (`project/instrukt/spec/domain/work`): whether
/// a project's live or delivered todo owns a linked worktree path or branch.
pub trait TodoWorkspaceOwnership: Send + Sync {
    /// Whether any `active`, `iceboxed`, or `delivered` todo of `project`
    /// records `worktree` (compared canonically) in its session bindings.
    fn owns_worktree(
        &self,
        project: &instrukt_core::ids::ProjectSlug,
        worktree: &std::path::Path,
    ) -> Result<bool, WorkInterfaceError>;

    /// Whether any `active`, `iceboxed`, or `delivered` todo of `project`
    /// owns `branch` on its todo row or in its session bindings.
    fn owns_branch(
        &self,
        project: &instrukt_core::ids::ProjectSlug,
        branch: &str,
    ) -> Result<bool, WorkInterfaceError>;
}

/// Scope recorded on a runner session attribution entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributionScope {
    Project(instrukt_core::ids::ProjectSlug),
    Company(instrukt_core::ids::ProjectSlug),
    Platform,
}

/// Role, model, scope, and doctrine window attributed to a runner-started or
/// rolled-over session (`project/instrukt/spec/feature/work/governed-activity`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAttributionRecord {
    pub session: SessionRef,
    pub attributed_at: jiff::Timestamp,
    pub role: instrukt_core::ids::RoleName,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub model_version: Option<String>,
    pub scope: AttributionScope,
    pub eval_fingerprint: Option<String>,
}

/// Runner → work seam for recording session attribution outside runner DB
/// transactions. Implementations fail open with a diagnostic log and never
/// delay or fail session startup.
pub trait SessionAttribution: Send + Sync {
    fn record(&self, record: &SessionAttributionRecord);
}

/// Convenience helper invoking `attribution` when wired, reading the current
/// eval fingerprint once from `home` without runtime I/O.
pub fn record_session_attribution(
    attribution: Option<&dyn SessionAttribution>,
    home: &instrukt_core::home::Home,
    session: SessionRef,
    role: instrukt_core::ids::RoleName,
    selection: Option<&instrukt_core::config::AgentSelection>,
    scope: AttributionScope,
    attributed_at: jiff::Timestamp,
) {
    let Some(attribution) = attribution else {
        return;
    };
    let eval_fingerprint = instrukt_core::publication::EvalFingerprint::current(home)
        .ok()
        .flatten()
        .map(|fp| fp.fingerprint);
    let (provider, model) = match selection {
        Some(sel) => (
            Some(sel.instance.as_str().to_owned()),
            Some(sel.model.clone()),
        ),
        None => (None, None),
    };
    attribution.record(&SessionAttributionRecord {
        session,
        attributed_at,
        role,
        provider,
        model,
        model_version: None,
        scope,
        eval_fingerprint,
    });
}

/// What the CLI wired into the runner for this invocation. The
/// implementations serve any project; the runner itself decides per
/// project whether `modules.todos` is on (`work-dispatch`, "Execution
/// contract"). A `None` work slot means the implementation is not available
/// in this build, and the runner dispatches no todos; a `None` evaluation
/// slot means this computer answers no evaluation requests.
#[derive(Clone, Default)]
pub struct RunnerWiring {
    /// Work's behavioral-activity extractor for runtime capture and retention
    /// completion; `Unavailable` when a harness omits the work owner.
    pub behavioral_extraction: BehavioralExtractionPort,
    /// Work's session-attribution sink for runner-started/woken/rolled-over sessions.
    pub session_attribution: Option<Arc<dyn SessionAttribution>>,
    /// Compiled runtime adapters registered at the CLI composition root.
    pub runtimes: crate::runtime::RuntimeRegistry,
    pub github_credentials: Option<Arc<dyn GitHubCredentials>>,
    /// Work's answers for automatic review, wired whether or not a
    /// project's todos module is on.
    pub review: Option<Arc<dyn AutomaticReview>>,
    pub work: Option<WorkPorts>,
    /// Work's lock-free todo workspace/branch ownership lookup, wired
    /// unconditionally for ad-hoc submission and reclamation.
    pub todo_ownership: Option<Arc<dyn TodoWorkspaceOwnership>>,
    pub workflow: Option<Arc<dyn WorkflowAssignments>>,
    /// Workflow's worktree standing, read for worktree reclamation.
    pub standings: Option<Arc<dyn WorktreeStandings>>,
    /// The company the runner hosts: its conversations. `None` hosts none.
    pub company: Option<Arc<dyn CompanyPorts>>,
    /// Work's answers to other computers' evaluation requests, apart from
    /// `work` because answering does not depend on todos pickup.
    pub evaluation: Option<Arc<dyn EvaluationAnswers>>,
    /// Work's answers to commands from the developer's other computers.
    pub peer_commands: Option<Arc<dyn PeerCommands>>,
    /// Stateless untrusted-text screening port supplied by the CLI composition root.
    pub screening: Option<Arc<dyn TextScreening>>,
    /// Core module wiring for publishing a newly fetched project checkout.
    pub publication: instrukt_core::interfaces::CoreWiring,
}

/// Outcome returned across the runner/screening port.
///
/// An `Unsafe` outcome intentionally omits the model's free-form reason so
/// untrusted screening text never crosses into logs, launches or alerts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreeningOutcome {
    Safe,
    Unsafe,
    Unsettled(String),
}

/// Inputs for one stateless untrusted-text screening call.
pub struct ScreeningRequest<'a> {
    pub home: &'a instrukt_core::home::Home,
    pub text: &'a str,
    pub gate: &'a instrukt_outside::Gate,
    pub meter: &'a instrukt_outside::CallMeter,
    pub caller: &'a str,
    pub stop: &'a (dyn Fn() -> bool + Sync),
    pub timeout: std::time::Duration,
}

/// Stateless untrusted-text screening port consumed by nightly feedback curation.
pub trait TextScreening: Send + Sync {
    fn screen(&self, request: ScreeningRequest<'_>) -> ScreeningOutcome;
}

/// Why a company port could not do what was asked, as the company words it.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct CompanyError(pub String);

/// Publishes raw addressed company inbound messages to the local NATS
/// JetStream conversation stream (`INSTRUKT_CONVERSATIONS`) with deterministic
/// `Nats-Msg-Id` deduplication.
pub trait ConversationPublisher: Send + Sync {
    fn publish(&self, msg_id: &str, payload: Vec<u8>) -> Result<(), String>;
}

/// Dependencies supplied by `instrukt run` when building the keyed conversation
/// consumer handler.
pub struct ConversationConsumerContext {
    pub home: instrukt_core::home::Home,
    pub current: instrukt_core::config::Current,
    pub env: instrukt_core::config::Env,
    pub runtimes: crate::runtime::RuntimeRegistry,
    pub clock: Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>,
    pub session_attribution: Option<Arc<dyn SessionAttribution>>,
}

/// The environment whose cold dialogue a company owner can classify.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryScope {
    Operator,
    Company(instrukt_core::ids::ProjectSlug),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct MembershipRevision(String);

impl MembershipRevision {
    pub fn new(reference: String) -> Self {
        Self(reference)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Membership {
    Confirmed,
    NotMember,
    Unavailable,
}

pub trait ColdMembership: Send + Sync {
    fn home(&self) -> &std::path::Path;
    fn scope(&self) -> &HistoryScope;
    fn revision(&self) -> &MembershipRevision;
    fn session(&self, session: &instrukt_core::ids::SessionRef) -> Membership;
    fn input(
        &self,
        session: &instrukt_core::ids::SessionRef,
        input: Option<&instrukt_core::ids::InputId>,
        run: Option<&instrukt_core::ids::RunId>,
    ) -> Membership;
    fn input_text<'a>(
        &self,
        session: &instrukt_core::ids::SessionRef,
        input: Option<&instrukt_core::ids::InputId>,
        run: Option<&instrukt_core::ids::RunId>,
        source_text: &'a str,
    ) -> Option<&'a str>;
}

#[derive(Debug, Clone)]
pub struct HostedHistoryHome {
    pub company: instrukt_core::ids::ProjectSlug,
    pub target: HostedHistoryTarget,
}

#[derive(Debug, Clone)]
pub enum HostedHistoryTarget {
    Available(instrukt_core::home::Home),
    Unavailable(String),
}

/// Company-owned observations and work, composed by the CLI.
pub trait CompanyPorts: Send + Sync {
    fn history_scope(
        &self,
        _home: &instrukt_core::home::Home,
    ) -> Result<HistoryScope, CompanyError> {
        Err(CompanyError("company history scope is unavailable".into()))
    }
    fn cold_membership(
        &self,
        _home: &instrukt_core::home::Home,
    ) -> Result<Arc<dyn ColdMembership>, CompanyError> {
        Err(CompanyError(
            "company history membership is unavailable".into(),
        ))
    }

    fn hosted_history_homes(
        &self,
        _home: &instrukt_core::home::Home,
    ) -> Result<Vec<HostedHistoryHome>, CompanyError> {
        Err(CompanyError(
            "hosted company history catalog is unavailable".into(),
        ))
    }
    /// Delivers a private MCP sign-in direct message directly through a company
    /// connector outside any SQLite lock.
    fn send_sign_in_direct_message(
        &self,
        _home: &instrukt_core::home::Home,
        _env: &instrukt_core::config::Env,
        _message: crate::mcp::SignInDirectMessage<'_>,
        _now: jiff::Timestamp,
    ) -> Result<(), CompanyError> {
        Err(CompanyError(
            "sign-in direct message delivery is unavailable".into(),
        ))
    }
    /// Runs bounded periodic conversation maintenance (settled
    /// `conversation_turns` retention pruning and removed-connector cleanup).
    fn maintain_conversations(
        &self,
        _home: &instrukt_core::home::Home,
        _admitted: &instrukt_core::config::Admitted,
        _now: jiff::Timestamp,
    ) -> Result<(), CompanyError> {
        Ok(())
    }
    /// The sessions that hold a company conversation, with the role each runs.
    fn role_sessions(
        &self,
        home: &instrukt_core::home::Home,
    ) -> Result<Vec<RoleSession>, CompanyError>;
    /// Whether `session` is owned by a company conversation binding.
    fn owns_session(
        &self,
        _home: &instrukt_core::home::Home,
        _session: &SessionRef,
    ) -> Result<bool, CompanyError> {
        Ok(false)
    }
    /// Sweeps enabled company inbound email responders through their declared
    /// mailbox MCP servers on the runner's sweep cadence.
    fn sweep_email_responders(
        &self,
        _home: &instrukt_core::home::Home,
        _env: &instrukt_core::config::Env,
        _admitted: &instrukt_core::config::Admitted,
        _screening: Option<&Arc<dyn TextScreening>>,
        _meter: &instrukt_outside::CallMeter,
        _now: jiff::Timestamp,
    ) -> Result<(), CompanyError> {
        Ok(())
    }
    /// Whether `admitted` hosts any company's connector.
    fn demand(&self, admitted: &instrukt_core::config::Admitted) -> bool;
    /// Prepares hosted connection supervision without opening outward
    /// connections yet; the caller invokes [`CompanySupervision::check`] once
    /// the conversation stream and consumer are prepared. Each connector kind
    /// is built here, once; a setting a kind refuses stops startup.
    fn start(&self, start: CompanyStart<'_>) -> Result<Box<dyn CompanySupervision>, CompanyError>;
    /// Builds the keyed-concurrency consumer handler serving
    /// `INSTRUKT_CONVERSATIONS` inside `instrukt run`.
    fn conversation_handler(
        &self,
        ctx: ConversationConsumerContext,
    ) -> Result<Arc<dyn crate::consumers::KeyedHandler>, CompanyError>;
    /// The conversations section of the inspection report; `admitted` is what
    /// the report read as admitted, `None` where nothing can be.
    fn status(
        &self,
        home: &instrukt_core::home::Home,
        now: jiff::Timestamp,
        admitted: Option<&instrukt_core::config::Admitted>,
    ) -> Result<serde_json::Value, CompanyError>;
    /// Whether `head` is an admitted knowledge proposal of the company
    /// repository checked out at `root`, against its remote-tracking
    /// canonical branch for `source` (`project/instrukt/spec/domain/company`,
    /// Knowledge proposal). When `source` is [`ProposalSource::Recorded`],
    /// reads a snapshot of the proposal store and never migrates or writes it.
    fn admitted_proposal(
        &self,
        home: &instrukt_core::home::Home,
        root: &std::path::Path,
        head: &instrukt_core::ids::CommitSha,
        source: ProposalSource,
    ) -> Result<bool, CompanyError>;
    /// The unestablished entries of the company repository checked out at
    /// `root` whose commit a remote-tracking branch holds, with their
    /// causes.
    fn unestablished_proposals(
        &self,
        home: &instrukt_core::home::Home,
        root: &std::path::Path,
    ) -> Result<Vec<UnestablishedProposal>, CompanyError>;
    /// The condition of the proposal store of the company repository
    /// checked out at `root`, derived each time it is asked.
    fn proposal_store(
        &self,
        home: &instrukt_core::home::Home,
        root: &std::path::Path,
    ) -> Result<ProposalStoreCondition, CompanyError>;
    /// Deliver an operator alert directly through the referenced company home's
    /// declared connector (`anomaly-notification`). Executes outside any SQLite
    /// lock.
    fn send_operator_alert(
        &self,
        _home: &instrukt_core::home::Home,
        _env: &instrukt_core::config::Env,
        _target: &instrukt_core::config::ConnectorNotify,
        _text: &str,
        _now: jiff::Timestamp,
    ) -> Result<(), CompanyError> {
        Err(CompanyError(
            "company connector alert delivery is unavailable".into(),
        ))
    }
    /// Deliver a persisted website chat reply (`company.website_chat.reply_posted`):
    /// push to any connected SSE stream in `instrukt run`, or send a late-reply
    /// email via `mail-delivery` when disconnected and a verified visitor email
    /// is available from the active email-wall contract.
    fn deliver_website_chat_reply(
        &self,
        _home: &instrukt_core::home::Home,
        _company: &ProjectSlug,
        _connector: &str,
        _conversation: &str,
        _seq: i64,
        _now: jiff::Timestamp,
    ) -> Result<(), CompanyError> {
        Ok(())
    }
    /// Provider-neutral conversation ingress verifier and local acceptance
    /// validator, independent of whether `Ports::start` has been called.
    fn conversation_intake(
        &self,
        _env: &instrukt_core::config::Env,
        _clock: Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>,
    ) -> Option<Arc<dyn ConversationIntake>> {
        None
    }
}

/// How a company head entered proposal admission (`project/instrukt/spec/domain/company`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalSource {
    /// Every commit added to the remote-tracking canonical branch must be a
    /// recorded local administrator proposal.
    Recorded,
    /// An open, non-draft, in-repository pull request from a runner-classified
    /// trusted human GitHub author, admitted on its canonical diff and strict
    /// company-knowledge path guard without local proposal records.
    TrustedHumanPullRequest,
}

/// A recorded commit whose speaker could not be established.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnestablishedProposal {
    /// The company's key.
    pub company: instrukt_core::ids::ProjectSlug,
    pub commit: instrukt_core::ids::CommitSha,
    /// Why its speaker could not be established.
    pub cause: String,
}

/// The condition of a company's proposal store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalStoreCondition {
    /// Readable as per-commit JSON files and writable, or not created yet with
    /// a folder it can be created in.
    Usable,
    /// The proposal folder or a recorded file cannot be read or validated: why.
    Unreadable(String),
    /// Its folder refuses a writer.
    Unwritable,
}

/// What [`CompanyPorts::start`] opens the connections with.
pub struct CompanyStart<'a> {
    pub home: &'a instrukt_core::home::Home,
    pub current: &'a instrukt_core::config::Current,
    pub env: &'a instrukt_core::config::Env,
    /// The operator's clock, as the connectors read it.
    pub clock: std::sync::Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>,
    pub publisher: Arc<dyn ConversationPublisher>,
    pub supervise: tokio::sync::mpsc::Sender<()>,
}

/// The hosted connections, supervised by the run loop; dropping them ends
/// them.
pub trait CompanySupervision: Send {
    /// Reconciles admitted connections and restarts any ended worker.
    fn check(&mut self);
}

impl std::fmt::Debug for RunnerWiring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunnerWiring")
            .field("work", &self.work.is_some())
            .field("todo_ownership", &self.todo_ownership.is_some())
            .field("github_credentials", &self.github_credentials.is_some())
            .field("review", &self.review.is_some())
            .field("workflow", &self.workflow.is_some())
            .field("company", &self.company.is_some())
            .field("evaluation", &self.evaluation.is_some())
            .field("screening", &self.screening.is_some())
            .finish()
    }
}

/// The configured identities automatic review reads: the App bots trusted
/// as pull-request authors, the reviewer identity's bot, and the selected
/// reviewer App's numeric ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewIdentities {
    /// Every configured App's bot other than the reviewer's.
    pub trusted_bots: Vec<instrukt_core::github::Bot>,
    pub reviewer: instrukt_core::github::Bot,
    /// Numeric GitHub App ID of the selected reviewer App (distinct from
    /// `reviewer.id`, which is the bot user ID).
    pub reviewer_app_id: u64,
}

/// What triggered verdict publication, candidate status verification, and
/// cold-computer recognition for one project's pass
/// (`github-apps`, Verdict publication).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishTrigger {
    pub sweep: bool,
    pub notice_commits: std::collections::BTreeSet<instrukt_core::ids::CommitSha>,
    pub notice_pulls: std::collections::BTreeSet<u64>,
}

/// Inputs to [`AutomaticReview::publish`].
pub struct PublishPass<'a> {
    pub project: &'a ProjectRef,
    pub repository: &'a str,
    pub eligible: &'a [(u64, instrukt_core::ids::CommitSha)],
    pub candidate: Option<&'a instrukt_core::ids::CommitSha>,
    pub trigger: &'a PublishTrigger,
    /// Whether configuration admitted contributor pull-request intake for this
    /// project (`AdmittedProject.contributor_intake`).
    pub contributor_intake: bool,
}

/// An eligible pull-request head and project state work needs to derive
/// coverage (`pull-request-review`, Which heads are reviewed).
pub struct PullHeadQuery<'a> {
    pub project: &'a ProjectRef,
    pub repository: &'a str,
    pub head: &'a instrukt_core::ids::CommitSha,
    /// Sorted eligible pull-request numbers whose head this commit is.
    pub pulls: &'a [u64],
    /// What triggered status verification for this pass.
    pub trigger: &'a PublishTrigger,
}

/// The active candidate and the project state work needs to derive its
/// coverage (`integration-gate`, Review coverage of a candidate).
pub struct CandidateQuery<'a> {
    pub project: &'a ProjectRef,
    pub repository: &'a str,
    pub candidate: &'a instrukt_core::ids::CommitSha,
    /// The eligible pull requests whose head the candidate is.
    pub pulls: &'a [u64],
    /// Whether the selected runtime holds each session an uncovered commit
    /// names.
    pub presence: &'a dyn crate::review::SessionPresence,
    /// What triggered status verification for this pass.
    pub trigger: &'a PublishTrigger,
}

/// What deriving a candidate's coverage found, as the runner acts on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CandidateFinding {
    /// The candidate has its verdict: its own, or a derived approval GitHub
    /// shows.
    Settled,
    /// Every commit is covered; the derived approval is recorded.
    Covered,
    /// A commit is not covered: the candidate is held, with workflow's
    /// decision on whose decisions it waits for and whether it owes its own
    /// review.
    Held(crate::review::HeldCandidate),
    /// One or more commits in the candidate are held by a local revised change
    /// request or unsatisfied pull-request owner gate; no candidate review is
    /// started.
    HeldByGate(Vec<crate::events::HeldGateFact>),
    /// The repository cannot answer; derived again next tick.
    CannotAnswer(String),
}

/// One open eligible pull request passed into [`AutomaticReview::observe_coreview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreviewObservedPull {
    pub pull_request: u64,
    pub head: instrukt_core::ids::CommitSha,
    pub base: Option<instrukt_core::ids::CommitSha>,
    pub target_reviewer: Option<SessionRef>,
}

/// In-memory cursor confirmation handle returned by
/// [`AutomaticReview::observe_coreview`].
pub trait CoreviewHandover: Send {
    fn confirm(self: Box<Self>, confirmed: &[ConfirmedCoreviewWake]) -> Result<(), String>;
}

/// Why no co-review input could be observed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoreviewFailure {
    /// The project or its Apps are not set up for it. Only a repair changes
    /// that, so the next sweep asks again.
    #[error("{0}")]
    Unready(String),
    /// GitHub or a local store did not answer: a later round tries again.
    #[error("{0}")]
    Unfinished(String),
}

/// Result of one automatic-PR co-review observation pass.
pub struct CoreviewPass {
    pub wakes: Vec<PendingCoreviewWake>,
    pub handover: Box<dyn CoreviewHandover>,
}

/// Work's answers the runner asks for automatic review
/// (`project/instrukt/spec/feature/runner/pull-request-review`).
/// One outside pull request head observed by the runner's shared conditional
/// pull-request listing (`contributor-pull-requests`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntakePull {
    pub number: u64,
    pub head: instrukt_core::ids::CommitSha,
}

/// Inputs to one Work-owned contributor pull-request intake pass.
pub struct IntakePass<'a> {
    pub project: &'a ProjectRef,
    pub api_url: &'a str,
    pub repository: &'a str,
    pub outside_pulls: &'a [IntakePull],
    /// True on periodic safety-net sweeps where GitHub re-reads are owed.
    pub sweep: bool,
    /// Pull-request / issue numbers explicitly named by incoming webhook notices.
    pub notice_pulls: &'a std::collections::BTreeSet<u64>,
}

/// Structured, reference-only private owner escalation returned when an outside
/// pull request head completes Stage 1–3 cleanly (carries zero raw model prose).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsidePrEscalation {
    pub pr_number: u64,
    pub head_sha: instrukt_core::ids::CommitSha,
    pub proposal_digest: String,
    pub pr_url: String,
    pub screening_flagged: bool,
    pub recommendation: String,
}

pub trait AutomaticReview: Send + Sync {
    /// The two identities' readiness on `repository`; a met answer carries
    /// the observation credential, and work keeps the publication
    /// credential for the pass.
    fn readiness(
        &self,
        repository: &str,
        now: Timestamp,
    ) -> instrukt_core::interfaces::ReviewReadiness;
    /// The configured identities.
    fn identities(&self) -> Result<ReviewIdentities, String>;
    /// The pull requests a todo's work lifecycle owns in `project`.
    fn todo_pulls(
        &self,
        project: &instrukt_core::ids::ProjectSlug,
    ) -> Result<std::collections::BTreeSet<u64>, String>;
    /// Whether `head` carries a verdict: evidence this computer holds, or
    /// what the reviewer bot already published.
    fn carries_verdict(
        &self,
        project: &instrukt_core::ids::ProjectSlug,
        head: &instrukt_core::ids::CommitSha,
    ) -> Result<bool, String>;
    /// Whether `commit`'s current verdict with work is needs work.
    fn needs_work(
        &self,
        project: &instrukt_core::ids::ProjectSlug,
        commit: &instrukt_core::ids::CommitSha,
    ) -> Result<bool, String>;
    /// Local-only check of candidate gate holds (revised change requests and
    /// unsatisfied pull-request owner gates), zero network I/O, evaluated on
    /// every project with an active candidate regardless of `review.automatic`.
    fn candidate_gate_holds(
        &self,
        project: &ProjectRef,
        candidate: &instrukt_core::ids::CommitSha,
        owner_approval_required: bool,
    ) -> Result<Vec<crate::events::HeldGateFact>, String>;
    /// Derives whether the active integration candidate `query` names is
    /// covered and records, publishes or withdraws its derived approval
    /// accordingly. `now` is the pass's moment; `clock` is read again when
    /// publication's credential is issued, since coverage may first have
    /// spent seconds.
    fn candidate(
        &self,
        query: &CandidateQuery<'_>,
        now: Timestamp,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<CandidateFinding, String>;
    /// Derives whether an eligible pull-request head `query` names is covered
    /// without gate holds, and if so persists its derived approval and delivers
    /// commit status + PR review.
    fn derive_pull_head(
        &self,
        query: &PullHeadQuery<'_>,
        now: Timestamp,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<bool, String>;
    /// Pure local check (zero GitHub calls, zero credentials): whether this
    /// project owes any verdict write, cold/triggered status or review read,
    /// candidate status write/check, or cold-computer recognition given
    /// `eligible`, `candidate`, and `trigger`.
    fn has_owed_publications(
        &self,
        project: &ProjectRef,
        eligible: &[(u64, instrukt_core::ids::CommitSha)],
        candidate: Option<&instrukt_core::ids::CommitSha>,
        trigger: &PublishTrigger,
    ) -> Result<bool, String>;
    /// Publishes every verdict this computer holds for `project`, and
    /// recognises what the reviewer bot already published for each eligible
    /// head it holds none of. Returns the commits recognised in this pass so
    /// observation asks no review for them without a local recognition mirror.
    fn publish(
        &self,
        pass: &PublishPass<'_>,
        now: Timestamp,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<std::collections::BTreeSet<instrukt_core::ids::CommitSha>, String>;
    /// The proposal pull-request credential's readiness on `repository`.
    fn proposal_readiness(
        &self,
        repository: &str,
        now: Timestamp,
    ) -> instrukt_core::interfaces::ReviewReadiness;
    /// Whether any pull request of `repository`, open or closed, has `head`
    /// as its head commit.
    fn heads_pull(
        &self,
        repository: &str,
        head: &instrukt_core::ids::CommitSha,
        clock: &dyn Fn() -> Timestamp,
    ) -> ProposalAnswer<bool>;
    /// Opens the pull request of the knowledge proposal `proposal` under the
    /// proposal credential, unless one is open with its branch as head.
    fn open_proposal(
        &self,
        proposal: &ProposalPull<'_>,
        clock: &dyn Fn() -> Timestamp,
    ) -> ProposalAnswer<ProposalOpening>;
    /// Observes pull-request co-review surfaces for `pulls` and returns
    /// coordinates-only wakes plus an in-memory cursor confirmation handle.
    fn observe_coreview(
        &self,
        project: &ProjectRef,
        pulls: &[CoreviewObservedPull],
        now: Timestamp,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<CoreviewPass, CoreviewFailure>;
    /// Outside pull requests permanently excluded from contributor intake
    /// because they were already adopted into a todo (`contributor-pull-requests`).
    fn adopted_pulls(
        &self,
        _project: &instrukt_core::ids::ProjectSlug,
    ) -> Result<std::collections::BTreeSet<u64>, String> {
        Ok(std::collections::BTreeSet::new())
    }
    /// Pure local check (zero GitHub calls): whether any currently open outside
    /// pull request owes GitHub status/comment publication or assessment work,
    /// or an adopted PR owes its continuation comment retry.
    fn has_owed_intake(
        &self,
        _project: &instrukt_core::ids::ProjectSlug,
        _outside_pulls: &[IntakePull],
    ) -> Result<bool, String> {
        Ok(false)
    }
    /// Runs one contributor pull-request intake pass over `pass.outside_pulls`
    /// and returns private, reference-only escalations for newly assessed heads.
    fn run_intake_pass(
        &self,
        _pass: &IntakePass<'_>,
        _now: Timestamp,
    ) -> Result<Vec<OutsidePrEscalation>, String> {
        Ok(Vec::new())
    }
    /// The pinned base of `head`'s current approving head verdict, when it
    /// has one that covers the canonical branch and any pull-request owner
    /// gate is satisfied on `head`.
    fn approved_head(
        &self,
        project: &instrukt_core::ids::ProjectSlug,
        pull_request: u64,
        head: &instrukt_core::ids::CommitSha,
        owner_approval_required: bool,
    ) -> Result<Option<instrukt_core::ids::CommitSha>, String>;
}

/// A knowledge proposal's pull request to open.
pub struct ProposalPull<'a> {
    /// The repository's checkout, whose commits the body names.
    pub root: &'a std::path::Path,
    /// `owner/name` on GitHub.
    pub repository: &'a str,
    /// The proposal's branch, the pull request's head.
    pub branch: &'a str,
    /// The canonical branch, the pull request's base.
    pub base: &'a str,
    /// The remote-tracking canonical branch the head's commits are read
    /// from.
    pub canonical: &'a str,
    pub head: &'a instrukt_core::ids::CommitSha,
}

/// Work's answer on the proposal GitHub boundary, distinguishing a temporary
/// unavailability ("GitHub cannot be asked") from a refusal
/// (`project/instrukt/spec/domain/work`, *Answers*).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalAnswer<T> {
    Answered(T),
    CannotAsk(String),
    Refused(String),
}

/// What opening a proposal's pull request did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalOpening {
    /// The pull request was opened, with this number.
    Opened(u64),
    /// A pull request with the branch as its head is already open.
    AlreadyOpen,
}

/// Work-owned, non-mutating inspection of shared-record GitHub prerequisites,
/// and of automatic review's.
pub trait GitHubReadiness:
    Send
    + Sync
    + instrukt_core::interfaces::AutomaticReviewReadiness
    + instrukt_core::interfaces::ProposalReadiness
{
    fn reflection_ready(
        &self,
        repository: &str,
        board: Option<&instrukt_core::config::BoardRef>,
        now: Timestamp,
    ) -> Result<(), instrukt_core::github::AppError>;
}

/// Bounded work-owned GitHub credentials, composed by CLI for observation.
pub trait GitHubCredentials: Send + Sync {
    fn credential(
        &self,
        repository: &str,
        operation: instrukt_core::github::Operation,
        now: Timestamp,
    ) -> Result<Arc<instrukt_core::github::Credential>, instrukt_core::github::AppError>;

    /// Reports an HTTP failure status observed while using a credential for
    /// `(repository, operation)` so the credential's owner decides whether the
    /// cached credential stays live (e.g. rate-limited) or is discarded.
    fn observe_http_status(
        &self,
        repository: &str,
        operation: instrukt_core::github::Operation,
        status: u16,
        rate_limited: bool,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_introduction_is_understood_between_computers_on_different_versions() {
        let earlier = serde_json::json!({
            "name": "Laptop", "build_computer": true,
            "projects": [{"project": "demo", "ready": false, "reason": "no compiler"}],
        });

        let read: Introduction = serde_json::from_value(earlier).unwrap();

        assert_eq!(read.name.as_deref(), Some("Laptop"));
        assert!(read.build_computer);
        assert!(read.fetches.is_empty());
        let sent = serde_json::to_value(&read).unwrap();
        assert_eq!(sent["projects"], serde_json::json!([]));
        assert!(sent.get("fetches").is_none());

        let with_fetch = Introduction {
            name: Some("Laptop".into()),
            build_computer: true,
            projects: [],
            fetches: vec![ProjectFetchStatus {
                project: ProjectSlug::parse("demo").unwrap(),
                state: ProjectFetchState::Failed {
                    reason: "permission denied".into(),
                },
            }],
        };
        let encoded = serde_json::to_value(&with_fetch).unwrap();
        assert_eq!(encoded["projects"], serde_json::json!([]));
        let decoded: Introduction = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, with_fetch);
    }

    #[test]
    fn an_offer_accepts_both_absent_and_present_repository() {
        let without = serde_json::json!({
            "offer": { "project": "demo", "role": "todo-owner", "chosen": false }
        });
        let read: PeerMessage = serde_json::from_value(without).unwrap();
        assert!(matches!(
            read,
            PeerMessage::Offer {
                repository: None,
                ..
            }
        ));
        let with = serde_json::json!({
            "offer": {
                "project": "demo",
                "role": "todo-owner",
                "repository": "acme/demo",
                "chosen": true
            }
        });
        let read: PeerMessage = serde_json::from_value(with).unwrap();
        assert!(matches!(
            read,
            PeerMessage::Offer {
                repository: Some(ref repo),
                chosen: true,
                ..
            } if repo == "acme/demo"
        ));
    }

    #[test]
    fn schedules_parse_an_instant_with_offset_or_five_cron_fields() {
        let at = TaskSchedule::parse("2026-11-03T10:00:00+01:00").unwrap();
        assert_eq!(
            at,
            TaskSchedule::At("2026-11-03T09:00:00Z".parse().unwrap())
        );
        let cron = TaskSchedule::parse("cron:*/5  9-17 * * MON-FRI").unwrap();
        assert_eq!(
            cron,
            TaskSchedule::Cron(CronExpr::parse("*/5 9-17 * * MON-FRI").unwrap())
        );
        for bad in [
            "",
            "tomorrow",
            "2026-11-03T10:00:00",
            "cron:* * * *",
            "cron:* * * * * *",
            "cron:@daily * * * *",
        ] {
            assert!(
                TaskSchedule::parse(bad).is_err(),
                "{bad:?} should be refused"
            );
        }
    }

    #[test]
    fn kinds_round_trip_their_names() {
        for kind in TodoKind::ALL {
            assert_eq!(kind.as_str().parse::<TodoKind>(), Ok(kind));
        }
        assert!("chore".parse::<TodoKind>().is_err());
    }
}
