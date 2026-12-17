//! Work-owned GitHub operations for outside contribution intake and adoption
//! (`project/instrukt/spec/feature/work/github-apps`, Outside contribution
//! readiness; `project/instrukt/spec/feature/runner/outside-contributions`;
//! `project/instrukt/spec/feature/work/contribution-adoption`).
//!
//! Each operation runs strictly under the project identity with its own
//! narrowly scoped installation credential; reviewer and author Apps are
//! never used for contribution intake, check publication, offers, or
//! disposition.

use std::collections::BTreeSet;
use std::sync::Arc;

use instrukt_core::github::{Bot, Credential};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::interfaces::ContributionReadinessReport;
use jiff::Timestamp;

/// Verified project App identity plus every configured App bot so the runner
/// can distinguish own-App pull requests and match only verified project-App
/// check runs and offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionIdentity {
    pub project_app_id: u64,
    pub project_bot: Bot,
    pub configured_bots: Vec<Bot>,
}

/// Conclusion published on a completed GitHub Check Run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckRunConclusion {
    Success,
    Failure,
    Neutral,
}

impl CheckRunConclusion {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Neutral => "neutral",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "success" => Some(Self::Success),
            "failure" => Some(Self::Failure),
            "neutral" => Some(Self::Neutral),
            _ => None,
        }
    }
}

/// Status of a GitHub Check Run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckRunStatus {
    Queued,
    InProgress,
    Completed,
}

impl CheckRunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "queued" => Some(Self::Queued),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            _ => None,
        }
    }
}

/// Request to create or update the project App's check run on a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRunPublishRequest {
    /// Existing check-run ID to update (`PATCH /check-runs/{id}`), or `None`
    /// to create (`POST /check-runs`).
    pub existing_id: Option<u64>,
    pub name: String,
    pub head_sha: CommitSha,
    pub external_id: String,
    pub status: CheckRunStatus,
    pub conclusion: Option<CheckRunConclusion>,
    pub title: String,
    pub summary: String,
    pub text: Option<String>,
}

/// Confirmed GitHub Check Run returned after creation, update, or listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedCheckRun {
    pub id: u64,
    pub name: String,
    pub head_sha: String,
    pub external_id: Option<String>,
    pub status: String,
    pub conclusion: Option<String>,
    pub app_id: Option<u64>,
    pub app_slug: Option<String>,
    pub output_title: Option<String>,
    pub output_summary: Option<String>,
}

/// Closed pull-request lifecycle state decoded once at the GitHub boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullState {
    Open,
    Closed,
}

impl PullState {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.eq_ignore_ascii_case("open") {
            Some(Self::Open)
        } else if raw.eq_ignore_ascii_case("closed") {
            Some(Self::Closed)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
        }
    }
}

/// Targeted live observation of one pull request under `Operation::ContributionRead`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedContributionPull {
    pub number: u64,
    pub state: PullState,
    pub draft: bool,
    pub merged: bool,
    pub title: String,
    pub body: String,
    pub html_url: String,
    pub head_sha: Option<CommitSha>,
    pub head_ref: String,
    pub head_repo_full_name: Option<String>,
    pub head_is_fork: bool,
    pub base_ref: String,
    pub base_sha: Option<CommitSha>,
    pub author_login: Option<String>,
    pub author_id: Option<u64>,
    pub author_node_id: Option<String>,
    pub author_is_bot: bool,
    pub author_association: Option<String>,
    pub updated_at: String,
}

/// One PR conversation comment returned in chronological order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionComment {
    pub id: u64,
    pub node_id: String,
    pub html_url: String,
    pub body: String,
    pub author_login: String,
    pub author_id: Option<u64>,
    pub author_node_id: Option<String>,
    pub author_is_bot: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Confirmed notice comment published on a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedNotice {
    pub comment_id: u64,
    pub node_id: String,
    pub html_url: String,
    pub created_at: String,
}

/// Target state for a pull-request disposition write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullStateAction {
    Close,
    Reopen,
}

impl PullStateAction {
    pub fn github_state(self) -> &'static str {
        match self {
            Self::Close => "closed",
            Self::Reopen => "open",
        }
    }
}

/// Failure modes on the contribution GitHub port, keeping missing permissions
/// distinct from transient unavailability, refusals, and incomplete reads.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ContributionPortError {
    /// The project App lacks the required installation or permission for this
    /// scoped operation; only this capability is withheld.
    #[error("{0}")]
    Unready(String),
    /// GitHub is unreachable, rate limited, or answered with a server error.
    #[error("{0}")]
    Unavailable(String),
    /// GitHub refused the request with a client error.
    #[error("{0}")]
    Refused(String),
    /// The response was truncated or unreadable (for example, incomplete
    /// collaborator pagination); caller must fail closed without acting on
    /// partial data.
    #[error("{0}")]
    Incomplete(String),
}

impl ContributionPortError {
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }
}

/// Scoped project-App GitHub operations for outside contribution intake and
/// adoption.
pub trait ContributionGitHub: Send + Sync {
    /// Non-mutating readiness check across all four scoped operations.
    fn readiness(&self, repository: &str, now: Timestamp) -> ContributionReadinessReport;

    /// Verified configured project App identity and all configured App bots.
    fn project_identity(&self) -> Result<ContributionIdentity, ContributionPortError>;

    /// Issues a scoped `Operation::ContributionRead` installation token for
    /// shared conditional PR observation and isolated Git reads.
    fn read_token(
        &self,
        repository: &str,
        now: Timestamp,
    ) -> Result<Arc<Credential>, ContributionPortError>;

    /// Work's currently tracked todo pull-request numbers for `project`, read
    /// locally without GitHub HTTP.
    fn todo_pulls(&self, project: &ProjectSlug) -> Result<BTreeSet<u64>, ContributionPortError>;

    /// Work's already-settled (adopted or declined) outside-contribution
    /// pull-request numbers for `(project, repository)`, read locally without
    /// GitHub HTTP.
    fn settled_pulls(
        &self,
        project: &ProjectSlug,
        repository: &str,
    ) -> Result<BTreeSet<u64>, ContributionPortError>;

    /// Lists check runs for `(repository, sha)` filtered by `check_name`
    /// under `Operation::ContributionRead`, failing closed if paginated pages
    /// are incomplete.
    fn list_check_runs(
        &self,
        repository: &str,
        sha: &CommitSha,
        check_name: &str,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Vec<ObservedCheckRun>, ContributionPortError>;

    /// Creates or updates a check run strictly under the project App's
    /// `Operation::ContributionCheck` (`checks: write`) credential.
    fn publish_check_run(
        &self,
        repository: &str,
        request: &CheckRunPublishRequest,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<ObservedCheckRun, ContributionPortError>;

    /// Resolves all project owners for `repository` under
    /// `Operation::ContributionRead`: every non-bot repository administrator
    /// across all pages of `/collaborators?permission=admin`, plus every
    /// configured `github.approvers` login verified through
    /// `collaborator_role` and `is_project_owner`, deduplicated. Fails closed
    /// on incomplete pagination so a partial owner set is never returned.
    fn resolve_owners(
        &self,
        repository: &str,
        configured_approvers: &[String],
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Vec<String>, ContributionPortError>;

    /// Targeted live fetch of one pull request under `Operation::ContributionRead`.
    fn fetch_pull(
        &self,
        repository: &str,
        pull_request: u64,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<ObservedContributionPull, ContributionPortError>;

    /// Posts a conversation notice on `pull_request` under
    /// `Operation::ContributionNotice` (`issues: write`).
    fn post_notice(
        &self,
        repository: &str,
        pull_request: u64,
        body: &str,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<PublishedNotice, ContributionPortError>;

    /// Lists all conversation comments on `pull_request` in chronological
    /// order under `Operation::ContributionRead`, failing closed if truncated.
    fn list_pr_comments(
        &self,
        repository: &str,
        pull_request: u64,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Vec<ContributionComment>, ContributionPortError>;

    /// Closes or reopens `pull_request` under `Operation::ContributionDisposition`
    /// (`pull_requests: write`).
    fn set_pull_state(
        &self,
        repository: &str,
        pull_request: u64,
        action: PullStateAction,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<ObservedContributionPull, ContributionPortError>;
}

/// Why untrusted-text screening judged a contribution head `unsafe`.
///
/// Trust marking is structural: model-written text can exist only inside
/// [`Self::Flagged`], so the renderer always renders it inertly and cannot
/// represent a contradictory trust/text pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreeningUnsafeReason {
    /// A screening model flagged the text and supplied a model-authored note.
    Flagged { model_reason: String },
    /// Screening could not confirm benignity without a model flag note (cutoff,
    /// invalid verdict, or endpoint rejection); publish fixed code-owned text only.
    Indeterminate,
}

/// Result of stateless untrusted-text screening on outside contribution text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenVerdict {
    /// Both independent screening checks returned `benign`.
    Safe,
    /// At least one screening check flagged or could not confirm benignity.
    Unsafe(ScreeningUnsafeReason),
    /// Screening endpoint was transiently unavailable; leave owed and never
    /// address owners unscreened.
    Waiting(String),
    /// Entry refusal (unconfigured or invalid endpoint / empty input); requires
    /// operator repair and never addresses owners unscreened.
    Refused(String),
    /// Cancelled via stop signal; leave owed.
    Stopped,
    /// Protocol, transport, or runtime defect (distinct from wait and refusal);
    /// requires repair and never addresses owners unscreened.
    Defect(String),
}

/// Result of one bounded capability-free model call assessing a screened
/// outside contribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssessCallVerdict {
    /// Complete bounded answer (`finish_reason == "stop"`).
    Answered(String),
    /// Non-defect refusal (entry refusal, cutoff, endpoint rejection, or
    /// malformed answer); leaves the head unassessed with fixed code-owned text.
    Refused(String),
    /// Endpoint transiently unavailable; leave owed while preserving completed
    /// screening progress in memory.
    Waiting(String),
    /// Cancelled via stop signal; leave owed while preserving completed
    /// screening progress in memory.
    Stopped,
    /// Non-transient protocol, transport, or runtime defect (distinct from
    /// refusal); leave owed and emit a repair diagnostic.
    Defect(String),
}

/// CLI-wired screening and capability-free call port for outside contribution
/// intake (`project/instrukt/spec/feature/runner/outside-contributions`).
pub trait ContributionScreening: Send + Sync {
    fn screen(
        &self,
        text: &str,
        meter: &instrukt_outside::CallMeter,
        caller: &str,
    ) -> ScreenVerdict;

    fn assess(
        &self,
        prompt: &str,
        max_tokens: u32,
        meter: &instrukt_outside::CallMeter,
        caller: &str,
    ) -> AssessCallVerdict;
}
