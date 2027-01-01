//! Typed producer facts and the open canonical event boundary.
//!
//! The acquisition enum is a producer model, not the received-event vocabulary.
//! Received envelopes preserve external types and unknown facts unchanged.

mod _catalog;
mod _envelope;
mod _producer;
mod _reference;
#[cfg(test)]
mod _tests;

use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, RunId, SessionRef, TodoId, TodoSlug};
use instrukt_core::machine::MachineId;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

pub use _catalog::{
    CatalogError, DataField, DataFieldType, DataValueKind, EventCatalog, EventDeclaration,
    LifecycleState, StateDeclaration, StateStanding,
};
pub use _envelope::{EmissionContext, EnvelopeError, EventEnvelope, EventTime, occurrence_id};
pub use _producer::{
    AgentsExhausted, AgentsReconfigured, AgentsRestored, CompanyMemberJoined, CompanyProcedureDue,
    DeadLettered, EventLost, ExhaustedAccount, OperatorAnomalyReported, OperatorAttentionNeeded,
    OperatorAttentionRequested, ProducerEvent, ReleaseHeld, WebsiteChatReplyPosted,
    WebsiteChatVisitorVerified,
};
pub use _reference::{EventHome, EventHomeOwner, EventRef, HomeKind, ReferenceKind};
pub use instrukt_core::event_type::{TypePattern, TypePatternError};

/// Identity and effective grants resolved at command admission.
#[derive(Clone, Copy)]
pub struct SignalCaller<'a> {
    pub session: Option<&'a SessionRef>,
    pub recorded: Option<&'a (
        instrukt_core::capabilities::Assignment,
        instrukt_core::capabilities::Capabilities,
    )>,
}

// One declaration defines the producer's Rust fields, wire name and catalog.
// A subject named `Any` declares any reference kind. Related kinds default to
// `Session`; an entry lists its own in brackets after the subject.
macro_rules! acquisition_events {
    ($($variant:ident, $name:literal, $description:literal, $delivery:ident, $subject:ident $([$($related:ident),+])? {
        $($field:ident: $ty:ty),* $(,)?
    });* $(;)?) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(tag = "event")]
        pub enum Event {
            $(#[doc = $description]
              #[serde(rename = $name)]
              $variant { $($field: $ty),* }),*
        }

        impl Event {
            pub const NAMES: &'static [&'static str] = &[$($name),*];

            pub fn name(&self) -> &'static str {
                match self { $(Self::$variant { .. } => $name),* }
            }

            pub fn declaration(&self) -> EventDeclaration {
                match self { $(Self::$variant { .. } => acquisition_events!(@declaration $name, $description, $delivery, $subject, [$($($related),+)?], $($field: $ty),*)),* }
            }

            pub fn declarations() -> Vec<EventDeclaration> {
                vec![$(acquisition_events!(@declaration $name, $description, $delivery, $subject, [$($($related),+)?], $($field: $ty),*)),*]
            }
        }
    };
    (@declaration $name:literal, $description:literal, $delivery:ident, $subject:ident, [$($related:ident),*], $($field:ident: $ty:ty),*) => {
        EventDeclaration {
            name: $name.into(), delivery_kind: instrukt_core::event_type::DeliveryKind::$delivery, version: 1, description: $description.into(),
            subject_kind: acquisition_events!(@subject $subject), home_kinds: vec![HomeKind::Project],
            data_fields: vec![$(DataField::of::<$ty>(stringify!($field).trim_start_matches("r#"))),*],
            related_kinds: acquisition_events!(@related $($related),*), state: None,
        }
    };
    (@related) => { vec![ReferenceKind::Session] };
    (@related $($related:ident),+) => { vec![$(ReferenceKind::$related),+] };
    (@subject Any) => { None };
    (@subject $subject:ident) => { Some(ReferenceKind::$subject) };
}

acquisition_events! {
    UpstreamChanged, "runner.upstream_changed", "A watched upstream ref changed.", State, RepositoryRef {
        project: ProjectSlug, remote: String, r#ref: String, revision: CommitSha
    };
    BranchSubmitted, "runner.branch_submitted", "A watched remote integration branch carries a head not yet contained in canonical main.", State, RepositoryRef {
        project: ProjectSlug, remote: String, r#ref: String, revision: CommitSha
    };
    CiCompleted, "runner.ci_completed", "The integrate candidate CI completed, including a no-CI observation.", State, Commit {
        project: ProjectSlug, candidate: CommitSha, result: CiResult
    };
    DependencyUpdateWaiting, "runner.dependency_update_waiting", "A configured dependency-update branch head needs an agent to settle it: checks failed, the pull request is held for an agent, or it stalled.", State, RepositoryRef {
        project: ProjectSlug, branch: String, head: CommitSha, pull_request: Option<u64>, reason: DependencyUpdateReason, failed: Vec<DependencyFailure>
    };
    MainFailing, "runner.main_failing", "Remote canonical main head completed CI red.", State, RepositoryRef {
        project: ProjectSlug, head: CommitSha
    };
    WorkflowFinalized, "workflow.finalized", "A finalize-ready todo was handed off to integration.", Occurrence, Todo {
        project: ProjectSlug, todo: TodoSlug, revision: CommitSha
    };
    CandidateHeld, "runner.candidate_held", "The active integration candidate is held: either for uncovered commits whose named sessions are answered, or for commits held by a revised change request or unsatisfied pull-request owner gate.", Occurrence, RepositoryRef {
        project: ProjectSlug, candidate: CommitSha, commits: Vec<HeldCommitFact>, gate_holds: Vec<HeldGateFact>
    };
    ReviewNeeded, "runner.review_needed", "A commit is owed an independent review: the current head of an eligible pull request, or an integration candidate.", State, Any {
        project: ProjectSlug, pull_request: Option<u64>, head_branch: Option<String>, base_branch: Option<String>, head: CommitSha, base: CommitSha, request: u64
    };
    ReviewDecisionNeeded, "runner.review_decision_needed", "A held integration candidate has an uncovered commit whose authoring session can decide whether it owes review.", Occurrence, Commit {
        project: ProjectSlug, candidate: CommitSha, commit: CommitSha, session: SessionRef
    };
    ReviewInputReceived, "runner.review_input_received", "Admitted pull-request co-review input reached a pull request whose target reviewer session is held by the runtime.", Occurrence, PullRequest {
        project: ProjectSlug, pull_request: u64, head: CommitSha, base: CommitSha, todo: Option<TodoSlug>, comment_key: String, surface_kind: CoreviewSurface, thread_key: String, diff_path: Option<String>, diff_line: Option<u64>, target_session: SessionRef
    };
    ReviewSuccessorNeeded, "runner.review_successor_needed", "Admitted pull-request co-review input reached a reviewed pull request whose recording reviewer session is no longer held by the runtime.", Occurrence, PullRequest {
        project: ProjectSlug, pull_request: u64, head: CommitSha, base: CommitSha, todo: Option<TodoSlug>, comment_key: String, surface_kind: CoreviewSurface, thread_key: String, diff_path: Option<String>, diff_line: Option<u64>, original_session: SessionRef
    };
    ProposalApproved, "runner.proposal_approved", "An approved, admitted knowledge proposal of a company home is ready for its standing integrator: an open pull request's current head with a current approving verdict covering the canonical branch.", State, PullRequest {
        project: ProjectSlug, pull_request: u64, head_branch: String, base_branch: String, head: CommitSha, base: CommitSha
    };
    WorktreeSubmitted, "runner.worktree_submitted", "A clean, non-canonical ad-hoc linked worktree head was submitted for integration.", State, RepositoryRef {
        project: ProjectSlug, branch: String, head: CommitSha, worktree: String, session: Option<SessionRef>, submission_id: String
    };
    AttentionExecutionStalled, "runner.attention.execution_stalled", "The session holding a todo's execution claim stopped, failed or is gone and its recovery did not move the work, or no session could be started from the model order available.", Occurrence, Todo {
        project: ProjectSlug, todo: TodoSlug, session: Option<SessionRef>, workflow_state: String, cause: StalledCause, model_order: Vec<String>
    };
    AttentionInputWaiting, "runner.attention.input_waiting", "The session holding a todo's execution claim began a wait for input while the todo does not wait on a person.", Occurrence, Todo {
        project: ProjectSlug, todo: TodoSlug, session: SessionRef, workflow_state: String, wait: u64
    };
    AttentionHoldPlaced, "runner.attention.hold_placed", "A change made on this computer placed a dispatch hold on a todo.", Occurrence, Todo {
        project: ProjectSlug, todo: TodoSlug, source: AttentionHoldSource, reason: String, placed_at: Timestamp
    };
    AttentionHoldReleased, "runner.attention.hold_released", "A change made on this computer removed a todo's dispatch hold.", Occurrence, Todo {
        project: ProjectSlug, todo: TodoSlug, source: AttentionHoldSource, placed_at: Timestamp
    };
    AttentionAttemptsFailing, "runner.attention.attempts_failing", "A role's attempt on a todo failed where an earlier attempt of that role on that todo already failed.", Occurrence, Todo {
        project: ProjectSlug, todo: TodoSlug, todo_id: TodoId, role: RoleName, attempt: u64, reason: String
    };
    AttentionFleetQuiet, "runner.attention.fleet_quiet", "The project's attention episode ended: its last active todo that is unheld and not a structural holder left active work or was held.", Occurrence, Todo {
        project: ProjectSlug, todo: TodoSlug, opened_by: String
    };
    AttentionMainAdvanced, "runner.attention.main_advanced", "Canonical main advanced to a newer remote commit while the project holds at least one active manual dispatch hold.", Occurrence, RepositoryRef {
        project: ProjectSlug, previous: CommitSha, head: CommitSha
    };
    AttentionRaised, "runner.attention.raised", "An agent raised a condition about active todos of the project it works in.", Occurrence, Todo [Todo, Session] {
        project: ProjectSlug, todo: TodoSlug, related: Vec<TodoSlug>, obligation: String, raise: String
    };
    AttentionAdhocTurnEnded, "runner.attention.adhoc_turn_ended", "An eligible ad hoc session turn ended in a project.", Occurrence, Session [Computer] {
        project: ProjectSlug, computer: MachineId, environment: Option<String>, computer_name: Option<String>, session: SessionRef, turn: RunId
    };
}

impl Event {
    pub const CI_COMPLETED: &'static str = "runner.ci_completed";
    pub const MAIN_FAILING: &'static str = "runner.main_failing";
    pub const CANDIDATE_HELD: &'static str = "runner.candidate_held";
    pub const REVIEW_DECISION_NEEDED: &'static str = "runner.review_decision_needed";
    pub const REVIEW_INPUT_RECEIVED: &'static str = "runner.review_input_received";
    pub const REVIEW_SUCCESSOR_NEEDED: &'static str = "runner.review_successor_needed";

    pub fn project(&self) -> &ProjectSlug {
        match self {
            Self::UpstreamChanged { project, .. }
            | Self::BranchSubmitted { project, .. }
            | Self::CiCompleted { project, .. }
            | Self::MainFailing { project, .. }
            | Self::DependencyUpdateWaiting { project, .. }
            | Self::WorkflowFinalized { project, .. }
            | Self::ReviewNeeded { project, .. }
            | Self::ReviewDecisionNeeded { project, .. }
            | Self::ReviewInputReceived { project, .. }
            | Self::ReviewSuccessorNeeded { project, .. }
            | Self::CandidateHeld { project, .. }
            | Self::ProposalApproved { project, .. }
            | Self::WorktreeSubmitted { project, .. }
            | Self::AttentionExecutionStalled { project, .. }
            | Self::AttentionInputWaiting { project, .. }
            | Self::AttentionHoldPlaced { project, .. }
            | Self::AttentionHoldReleased { project, .. }
            | Self::AttentionAttemptsFailing { project, .. }
            | Self::AttentionFleetQuiet { project, .. }
            | Self::AttentionMainAdvanced { project, .. }
            | Self::AttentionRaised { project, .. }
            | Self::AttentionAdhocTurnEnded { project, .. } => project,
        }
    }

    /// The declared source occurrence key, independent of JSON field order,
    /// enrichment, source computer, timestamps or transport positions.
    pub fn occurrence_id(&self) -> String {
        let mut key = vec![self.name(), self.project().as_str()];
        match self {
            Self::UpstreamChanged {
                remote,
                r#ref,
                revision,
                ..
            }
            | Self::BranchSubmitted {
                remote,
                r#ref,
                revision,
                ..
            } => key.extend([remote.as_str(), r#ref.as_str(), revision.as_str()]),
            Self::CiCompleted {
                candidate, result, ..
            } => key.extend([candidate.as_str(), result.as_str()]),
            Self::MainFailing { head, .. } => key.push(head.as_str()),
            // A candidate is reported held once per hold fingerprint so a
            // post-green or post-derivation gate hold wakes the integrator even
            // after an earlier uncovered-commits report.
            Self::CandidateHeld {
                candidate,
                gate_holds,
                ..
            } => {
                if gate_holds.is_empty() {
                    key.push(candidate.as_str());
                } else {
                    let mut parts: Vec<String> = gate_holds
                        .iter()
                        .map(|h| {
                            format!(
                                "{}:{}:{}",
                                h.commit.as_str(),
                                h.cause.as_str(),
                                h.pull_request.map(|p| p.to_string()).unwrap_or_default()
                            )
                        })
                        .collect();
                    parts.sort();
                    parts.dedup();
                    key.push(candidate.as_str());
                    key.extend(parts.iter().map(String::as_str));
                    return occurrence_id(&key);
                }
            }
            Self::DependencyUpdateWaiting {
                branch,
                head,
                pull_request,
                reason,
                failed,
                ..
            } => match reason {
                DependencyUpdateReason::Stalled => {
                    let pr = pull_request.map(|n| n.to_string()).unwrap_or_default();
                    return occurrence_id(&[
                        self.name(),
                        self.project().as_str(),
                        branch,
                        &pr,
                        reason.as_str(),
                    ]);
                }
                DependencyUpdateReason::Held => {
                    return occurrence_id(&[
                        self.name(),
                        self.project().as_str(),
                        branch,
                        head.as_str(),
                        reason.as_str(),
                    ]);
                }
                DependencyUpdateReason::Failing => {
                    let mut parts: Vec<String> = failed
                        .iter()
                        .map(|f| {
                            format!(
                                "{}:{}:{}:{}",
                                f.kind.as_str(),
                                f.id.map(|id| id.to_string()).unwrap_or_default(),
                                f.name,
                                f.conclusion.as_deref().unwrap_or("")
                            )
                        })
                        .collect();
                    parts.sort();
                    parts.dedup();
                    let mut full: Vec<&str> = vec![
                        self.name(),
                        self.project().as_str(),
                        branch,
                        head.as_str(),
                        reason.as_str(),
                    ];
                    full.extend(parts.iter().map(String::as_str));
                    return occurrence_id(&full);
                }
            },
            Self::WorkflowFinalized { todo, revision, .. } => {
                key.extend([todo.as_str(), revision.as_str()])
            }
            Self::ReviewNeeded { head, request, .. } => {
                return review_request_id(self.project(), head, *request);
            }
            Self::ReviewDecisionNeeded {
                project,
                commit,
                session,
                ..
            } => {
                return occurrence_id(&[
                    self.name(),
                    project.as_str(),
                    commit.as_str(),
                    &session.to_string(),
                ]);
            }
            Self::ReviewInputReceived {
                project,
                pull_request,
                comment_key,
                ..
            }
            | Self::ReviewSuccessorNeeded {
                project,
                pull_request,
                comment_key,
                ..
            } => {
                // Each co-review input piece `(project, pull_request, comment_key)` is
                // delivered at most once across both live-reviewer and successor routes
                // (`review-conversation`, "Each piece reaches the reviewer once").
                return occurrence_id(&[
                    "runner.review_coreview_input",
                    project.as_str(),
                    &pull_request.to_string(),
                    comment_key.as_str(),
                ]);
            }
            Self::ProposalApproved { head, .. } => key.push(head.as_str()),
            Self::WorktreeSubmitted { submission_id, .. } => key.push(submission_id.as_str()),
            Self::AttentionExecutionStalled {
                todo,
                session,
                workflow_state,
                model_order,
                ..
            } => {
                let started = match session {
                    Some(session) => vec![session.to_string()],
                    None => model_order.clone(),
                };
                key.push(todo.as_str());
                key.extend(started.iter().map(String::as_str));
                key.push(workflow_state.as_str());
                return occurrence_id(&key);
            }
            Self::AttentionInputWaiting {
                todo,
                session,
                wait,
                ..
            } => {
                return occurrence_id(&[
                    self.name(),
                    self.project().as_str(),
                    todo.as_str(),
                    &session.to_string(),
                    &wait.to_string(),
                ]);
            }
            Self::AttentionHoldPlaced {
                todo,
                source,
                placed_at,
                ..
            }
            | Self::AttentionHoldReleased {
                todo,
                source,
                placed_at,
                ..
            } => {
                return occurrence_id(&[
                    self.name(),
                    self.project().as_str(),
                    todo.as_str(),
                    &placed_at.to_string(),
                    source.as_str(),
                ]);
            }
            Self::AttentionAttemptsFailing {
                todo,
                todo_id,
                role,
                attempt,
                ..
            } => {
                return occurrence_id(&[
                    self.name(),
                    self.project().as_str(),
                    todo.as_str(),
                    todo_id.as_str(),
                    role.as_str(),
                    &attempt.to_string(),
                ]);
            }
            Self::AttentionFleetQuiet { opened_by, .. } => key.push(opened_by.as_str()),
            Self::AttentionMainAdvanced { head, .. } => key.push(head.as_str()),
            Self::AttentionRaised { raise, .. } => key.push(raise.as_str()),
            Self::AttentionAdhocTurnEnded {
                computer,
                session,
                turn,
                ..
            } => {
                return occurrence_id(&[
                    self.name(),
                    self.project().as_str(),
                    computer.as_str(),
                    &session.to_string(),
                    turn.as_str(),
                ]);
            }
        }
        occurrence_id(&key)
    }
}

/// The occurrence identity of review request `request` for `head` of
/// `project`: the project, the commit and the request number
/// (`pull-request-review`, "Review requests").
pub fn review_request_id(project: &ProjectSlug, head: &CommitSha, request: u64) -> String {
    occurrence_id(&[
        "runner.review_needed",
        project.as_str(),
        head.as_str(),
        &request.to_string(),
    ])
}

/// One uncovered commit of a held candidate, as `runner.candidate_held`
/// carries it: each session it names and what follows for it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HeldCommitFact {
    pub commit: CommitSha,
    pub sessions: Vec<HeldSessionFact>,
}

/// Why a local review or owner gate holds a commit in an integration candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateHoldCause {
    RevisedChangesRequested,
    OwnerGate,
}

impl GateHoldCause {
    pub fn as_str(self) -> &'static str {
        match self {
            GateHoldCause::RevisedChangesRequested => "revised_changes_requested",
            GateHoldCause::OwnerGate => "owner_gate",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "revised_changes_requested" => Some(GateHoldCause::RevisedChangesRequested),
            "owner_gate" => Some(GateHoldCause::OwnerGate),
            _ => None,
        }
    }
}

/// One gate-held commit of a held candidate, as `runner.candidate_held`
/// carries it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HeldGateFact {
    pub commit: CommitSha,
    pub cause: GateHoldCause,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<u64>,
}

/// A session an uncovered commit names, and whether it was asked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HeldSessionFact {
    pub session: String,
    pub decision: HeldDecision,
}

/// What follows for a session an uncovered commit names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldDecision {
    /// The session is asked to decide.
    Asked,
    /// No author of ours can decide through it.
    NotHeld,
}

/// Why an open dependency update needs an agent to settle it
/// (`event-activation`, Dependency-update observation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyUpdateReason {
    /// Commit CI is red (failed check run or commit status) with no running check runs.
    Failing,
    /// Matching open non-draft PR carries the `needs-agent` hold label with green CI (or no CI at sweep).
    Held,
    /// Matching open non-draft PR neither failing nor held has been open at least 7 days at sweep.
    Stalled,
}

impl DependencyUpdateReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Failing => "failing",
            Self::Held => "held",
            Self::Stalled => "stalled",
        }
    }
}

/// Whether a failed CI entry on a dependency head came from a GitHub check run or commit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyCheckKind {
    CheckRun,
    Status,
}

impl DependencyCheckKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CheckRun => "check_run",
            Self::Status => "status",
        }
    }
}

/// One failed check run or commit status reported on a failing dependency head.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DependencyFailure {
    pub kind: DependencyCheckKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
}

/// A completed CI result for one candidate commit. How GitHub's combined
/// status and check-run conclusions map onto it is the runner's
/// event-source translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiResult {
    Success,
    Failure,
    /// The project has no CI: the canonical branch's head carries no
    /// status and no check run, and the candidate has nothing reported
    /// either (`integration-gate`, "Project without CI"). The integrator
    /// verifies the candidate with the project's local test action.
    NoCi,
}

/// How the execution behind a stalled todo ended up stalled
/// (`fleet-attention`, Attention conditions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StalledCause {
    /// The session stopped and the recovery its contract provides did not
    /// move the work.
    Stopped,
    /// The session's turn ended failed.
    Failed,
    /// The runtime no longer knows the session.
    Gone,
    /// No session could be started from the model order available.
    NeverStarted,
}

/// One of the three GitHub pull-request co-review surfaces observed for
/// pull-request conversation (`review-conversation`, `pull-request-review`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreviewSurface {
    PrIssueComments,
    PrReviews,
    PrReviewComments,
}

impl CoreviewSurface {
    pub const ALL: [Self; 3] = [
        Self::PrIssueComments,
        Self::PrReviews,
        Self::PrReviewComments,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PrIssueComments => "pr_issue_comments",
            Self::PrReviews => "pr_reviews",
            Self::PrReviewComments => "pr_review_comments",
        }
    }
}

impl std::fmt::Display for CoreviewSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The source of a dispatch hold, as fleet attention carries it. Work's own
/// hold source maps onto it (`dependencies-and-holds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionHoldSource {
    Manual,
    Automatic,
    #[serde(rename = "github")]
    GitHub,
}

impl AttentionHoldSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Automatic => "automatic",
            Self::GitHub => "github",
        }
    }
}

/// Whether an append added a new event or met its idempotency key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendOutcome {
    Appended,
    AlreadyLogged,
}

/// The event log could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum EventLogError {
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
    #[error(transparent)]
    Machine(#[from] instrukt_core::machine::MachineError),
    #[error(transparent)]
    State(#[from] crate::state::StateError),
}

/// Appending to the runner's event log, idempotently by the event's key,
/// inside the caller's write transaction: the event commits with the change
/// it records, or not at all.
pub trait EventLog: Send + Sync {
    fn append(
        &self,
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        event: &Event,
    ) -> Result<AppendOutcome, EventLogError>;
}
