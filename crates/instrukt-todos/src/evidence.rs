//! Work's evidence read contract for workflow: the record of one todo as
//! the fact provider reads it (`docs/project/spec/domain/work.md`,
//! "Published contracts": "evidence read capabilities for workflow";
//! `docs/project/spec/domain/workflow.md`, "Flavor-facing contract", the
//! fact table).
//!
//! Work implements [`WorkEvidence`] over its local-leading record; workflow
//! translates a [`TodoEvidence`] (plus repository observations it makes
//! itself: worktree, branch and remote heads, review notes) into the
//! engine's typed facts. The types carry recorded evidence only — no
//! currency, drift or readiness judgment, which are workflow's.
//!
//! The work context owns this contract and implements it; the workflow
//! context consumes it. It changes only additively, so the fact provider
//! never meets a renamed or removed field.

use std::path::PathBuf;

use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_runner::interfaces::{
    ProjectRef, SessionBinding, TaskTiming, TodoKind, WorkInterfaceError,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Reading one todo's recorded evidence.
pub trait WorkEvidence: Send + Sync {
    /// The record of `todo` in `project` as evidence, pulled through from
    /// GitHub first when it is a local item (`github-record`,
    /// "Local-leading pull-through"); `None` when the project has no todo
    /// with that slug. A conflicted item refuses with
    /// [`WorkInterfaceError::Conflicted`]. Delivered and removed todos
    /// within their retention are returned read-only.
    fn evidence(
        &self,
        project: &ProjectRef,
        todo: &TodoSlug,
    ) -> Result<Option<TodoEvidence>, WorkInterfaceError>;

    /// The record of the todo with durable identity `id` in `project`, as
    /// [`WorkEvidence::evidence`] reads it, retained entries included; `None`
    /// when the project has no todo with that identity. A slug may be
    /// reused; an identity names one todo for good.
    fn evidence_by_id(
        &self,
        project: &ProjectRef,
        id: &crate::work::TodoId,
    ) -> Result<Option<TodoEvidence>, WorkInterfaceError>;

    /// The todos of `project` this computer's record holds, delivered and
    /// removed ones within their retention included, that `listed` names:
    /// a binding recorded one of its worktrees, or the todo's work branch,
    /// recorded on it or on one of its attempts, is one of its branches.
    /// Read from the local record alone: no other todo is read, no GitHub
    /// request is made and nothing is pulled through. Prerequisites are left
    /// unexpanded (empty), since expanding a structural holder may read
    /// GitHub.
    fn local_evidence(
        &self,
        project: &ProjectRef,
        listed: &ListedResources,
    ) -> Result<Vec<TodoEvidence>, WorkInterfaceError>;
}

/// What git lists on a computer that may name a todo: worktree paths, as
/// git lists them and as the filesystem resolves them, and branch names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListedResources {
    pub worktrees: Vec<PathBuf>,
    pub branches: Vec<String>,
}

/// A todo's record as evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoEvidence {
    /// The todo's durable identity, stable across renames and never reused.
    pub id: crate::work::TodoId,
    pub project: ProjectSlug,
    pub slug: TodoSlug,
    pub kind: TodoKind,
    pub status: TodoStatus,
    /// The record's revision: advanced by every accepted change to it.
    pub revision: u64,
    /// Every artifact with its retained versions.
    pub artifacts: Vec<ArtifactHistory>,
    /// The stamp ledger, oldest first.
    pub stamps: Vec<StampRecord>,
    /// The item-level execution claim, while held (`claim.held`).
    pub claim: Option<ClaimRecord>,
    /// Per-role session bindings, retained after their sessions end
    /// (`sessions.bound`, `worktree.path`).
    pub bindings: Vec<RoleBinding>,
    pub branch: Option<String>,
    /// The dispatch hold, while set.
    pub hold: Option<HoldRecord>,
    /// The prerequisites, with structural holders expanded to the todos
    /// whose milestones satisfy them (`dependencies-and-holds`,
    /// "Structural holders").
    pub prerequisites: Vec<Prerequisite>,
    /// The confirmed delivered commit (`delivery.commit`).
    pub delivery: Option<CommitSha>,
    /// A task's schedule and last firing.
    pub timing: Option<TaskTiming>,
    /// Raw pull-request owner-gate facts from `state/instrukt.db` and
    /// `review.owner_approval`, when applicable.
    pub owner_gate: Option<PullRequestOwnerGate>,
    /// Recorded provenance when this todo was created by adopting an outside
    /// contribution (`project/instrukt/spec/feature/work/contribution-adoption`).
    pub adopted_contribution: Option<AdoptedContribution>,
}

/// Recorded provenance of an adopted outside contribution.
///
/// Carries typed source coordinates, comparison identity, and owner decision
/// evidence only — never raw proposal text, so outside text stays out of
/// evaluation and read models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptedContribution {
    pub repository: String,
    pub pull_request: u64,
    pub source_url: String,
    pub offer_id: instrukt_core::ids::OfferId,
    pub comparison_digest: instrukt_core::ids::ComparisonDigest,
    pub head: CommitSha,
    pub comparison_base: CommitSha,
    pub target_branch: String,
    pub contributor_login: String,
    pub owner_actor: String,
    pub decision_comment_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_comment_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decision_writers: Vec<String>,
    pub decided_at: Timestamp,
    pub input_digest: ContentDigest,
}

/// Raw pull-request owner-gate facts for a todo: whether an owner gate applies
/// and which head commits carry recorded owner approval.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestOwnerGate {
    pub owner_gated: bool,
    pub approved_heads: std::collections::BTreeSet<CommitSha>,
}

/// One upstream artifact a version was derived from, as it stood when the
/// version was written: its current digest then, or `None` when it did
/// not exist (`workflow` domain: drift facts come from recorded
/// provenance). Drift compares these with the upstream's current digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upstream {
    pub artifact: ArtifactName,
    pub digest: Option<ContentDigest>,
}

pub use instrukt_runner::interfaces::TodoStatus;

/// The name an artifact is written under (`instrukt todo artifacts write
/// <slug> <name> …`). Its identity in the record is its provider address;
/// the name is how commands and facts address it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArtifactName(String);

impl ArtifactName {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ArtifactName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Artifact names the fact table reads, plus the intent record `input` and
/// the build lane's `deferrals`. They are the names the sdlc procedures
/// write and read (`instrukt todo artifacts write {slug} <name>`),
/// hyphenated; fact names keep underscores (`implementation_plan.digest`),
/// and the workflow's fact provider maps between them.
pub mod artifact_names {
    pub const INPUT: &str = "input";
    pub const PRD: &str = "prd";
    pub const ARCHITECTURE: &str = "architecture";
    pub const DIAGNOSIS: &str = "diagnosis";
    pub const IMPLEMENTATION_PLAN: &str = "implementation-plan";
    pub const TASK_PLAN: &str = "task-plan";
    pub const PRD_REVIEW_FINDINGS: &str = "prd-review-findings";
    pub const ARCHITECTURE_REVIEW_FINDINGS: &str = "architecture-review-findings";
    pub const PLAN_REVIEW_FINDINGS: &str = "plan-review-findings";
    pub const QUALITY_CHECKLIST: &str = "quality-checklist";
    pub const DEFERRALS: &str = "deferrals";
    /// The build review's complete report, which a build-review verdict
    /// binds (`stamps`, "Stamp forms").
    pub const REVIEW_FINDINGS: &str = "review-findings";
    /// Investigation notes the plan draft reads (`lifecycle/prepare/plan-draft`).
    pub const INVESTIGATION: &str = "investigation";
    /// The breadcrumb artifact (`todo-creation-discipline`).
    pub const LOG: &str = "log";
    /// The live verification's complete report, which a verification
    /// disposition binds (`stamps`, "Verification dispositions").
    pub const VERIFICATION_FINDINGS: &str = "verification-findings";
}

/// The ordered set of intent and preparation artifacts whose latest versions
/// define a todo's current preparation (`stamps`, "Preparation digest").
pub const PREPARATION_ARTIFACTS: [&str; 5] = [
    artifact_names::INPUT,
    artifact_names::PRD,
    artifact_names::DIAGNOSIS,
    artifact_names::ARCHITECTURE,
    artifact_names::IMPLEMENTATION_PLAN,
];

/// A content digest of one artifact version. Its text form is work's to
/// define; the provider compares digests for equality and renders them as
/// fact values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContentDigest(String);

impl ContentDigest {
    pub fn new(digest: impl Into<String>) -> Self {
        Self(digest.into())
    }

    /// The digest of `content` as work records it (`sha256:<hex>` of its
    /// UTF-8 bytes): artifact versions, and the snippets grounding
    /// evidence names, so a reader digests current content the same way.
    pub fn of(content: &str) -> Self {
        use sha2::{Digest as _, Sha256};
        Self(format!(
            "sha256:{}",
            hex::encode(Sha256::digest(content.as_bytes()))
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ContentDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// An artifact with its retained versions, oldest first; the last is
/// current (`github-record`, "Artifacts and stamps").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactHistory {
    pub name: ArtifactName,
    pub versions: Vec<ArtifactVersion>,
}

/// One saved version: its digest, workflow writer and creation time, and
/// its provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactVersion {
    pub digest: ContentDigest,
    pub writer: Actor,
    pub created: Timestamp,
    /// The upstream artifacts this version derives from, as recorded when
    /// it was written (see [`upstream_of`]); empty for an artifact with no
    /// upstream, and for versions written before provenance was recorded.
    pub derived_from: Vec<Upstream>,
    /// Its place in the todo's record order: one counter per todo,
    /// incremented by every artifact version and every stamp, so the order
    /// is total whatever the timestamps.
    pub sequence: u64,
    /// The grounding recorded when it was written (`artifact-currency`,
    /// "Drift evidence").
    pub grounding: Grounding,
}

/// What an artifact version was grounded on when it was written: the
/// canonical branch's head, the code paths and snippets its content
/// declares, and, derived, the snippets the todo owns and its
/// prerequisites' artifacts. Snippet digests are [`ContentDigest::of`] the
/// snippet file's text, read from the project's working tree, or from the
/// published home copy for a snippet the project does not hold.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grounding {
    /// The canonical branch's head commit; `None` with no head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<CommitSha>,
    /// The paths and directory prefixes of the content's fenced
    /// `referenced-paths` blocks, as declared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_paths: Vec<String>,
    /// The snippets the content's `@` references name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_snippets: Vec<SnippetDigest>,
    /// The snippets the todo owns: those it delivers or holds pending
    /// material for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owned_snippets: Vec<SnippetDigest>,
    /// Each prerequisite's artifacts of the kinds this artifact derives
    /// from ([`upstream_of`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<DependencyDigest>,
}

/// A snippet and its digest then; `None` when it did not resolve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetDigest {
    pub id: instrukt_core::ids::SnippetId,
    pub digest: Option<ContentDigest>,
}

/// A prerequisite todo's artifact and its current digest then; `None` when
/// the prerequisite had no such artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyDigest {
    /// The prerequisite's durable identity: compare against the todo with
    /// this identity, never by slug (a slug may be reused). `None` in a
    /// record written before identities were recorded: that dependency
    /// grounding is incomplete provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<crate::work::TodoId>,
    /// The slug the prerequisite had then, for display.
    pub todo: TodoSlug,
    pub artifact: ArtifactName,
    pub digest: Option<ContentDigest>,
}

/// The artifacts an artifact is derived from (`artifact-currency`,
/// "Substantive settlement": requirements from intent, architecture from
/// requirements, a plan from everything above it).
pub fn upstream_of(artifact: &str) -> &'static [&'static str] {
    use artifact_names::{ARCHITECTURE, DIAGNOSIS, IMPLEMENTATION_PLAN, INPUT, PRD, TASK_PLAN};
    match artifact {
        PRD | DIAGNOSIS | TASK_PLAN => &[INPUT],
        ARCHITECTURE => &[INPUT, PRD],
        IMPLEMENTATION_PLAN => &[INPUT, PRD, ARCHITECTURE, DIAGNOSIS],
        _ => &[],
    }
}

/// The reviews a kickback invalidates: the plan's review. Also what a
/// kickback recorded before the field existed reads as.
pub fn plan_review_only() -> Vec<PreparationReview> {
    vec![PreparationReview::PlanReview]
}

/// Who acted: a session, a GitHub account, or a named person outside any
/// session (`stamps`, "Evidence and attribution": no identity is guessed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Session(SessionRef),
    GitHub { login: String },
    Person { name: String },
}

/// Model identity on a stamp; absent outside an agent session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelIdentity {
    pub model: String,
    pub version: String,
}

/// One stamp: its fact and the envelope every stamp carries (`stamps`,
/// "Evidence and attribution").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StampRecord {
    /// GitHub decision source comment key (`issue-comment:<id>`,
    /// `pr-review:<id>`, `pr-review-comment:<id>`), when recorded from GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_comment_key: Option<String>,
    pub fact: StampFact,
    pub at: Timestamp,
    pub actor: Actor,
    pub model: Option<ModelIdentity>,
    /// The published eval fingerprint copied at write time; `None` before
    /// any publication recorded one.
    pub eval_fingerprint: Option<String>,
    /// The role the acting session played, where known.
    pub role: Option<RoleName>,
    /// The audit-only `--human-involved` declaration, where given.
    pub human_involved: Option<bool>,
    /// Its place in the todo's record order (see
    /// [`ArtifactVersion::sequence`]).
    #[serde(default)]
    pub sequence: u64,
    /// What `model` says: absent outside a session, unknown when the
    /// session's runtime could not report it, reported otherwise.
    #[serde(default)]
    pub model_provenance: ModelProvenance,
}

/// Where a stamp's model identity stands (`stamps`, "Evidence and
/// attribution"): no identity is guessed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelProvenance {
    /// The actor acted outside an agent session: no model.
    #[default]
    OutsideSession,
    /// An agent session whose runtime has no `model` template, or whose
    /// template failed: the model is explicitly unknown.
    Unknown,
    /// The session's runtime reported the model and version.
    Reported,
}

/// A preparation review phase (`--phase prd_review|architecture_review|plan_review`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreparationReview {
    PrdReview,
    ArchitectureReview,
    PlanReview,
}

/// A preparation review verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    Approve,
    NeedsWork,
}

/// A build review verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildVerdict {
    Approve,
    ChangesRequested,
}

/// What an approval authorizes (`--prd-approved`, `--task-approved`,
/// `--irreversible-sign-off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalGate {
    Prd,
    Task,
    Irreversibility,
}

/// The GitHub label action that recorded a comment-less one-click sign-off
/// (`project/instrukt/spec/feature/work/approvals`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubActionSource {
    pub issue: u64,
    pub action_id: u64,
    pub label: String,
    pub event: String,
}

/// Who approved: a human (`--by human`). `Peer` is read from approvals
/// recorded before approvals became a human's alone; it satisfies no gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovedBy {
    Human,
    Peer,
}

/// A drift classification an agent recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftClass {
    Cosmetic,
    Substantive,
}

/// What is established about a candidate commit's live behavior
/// (`stamps`, "Verification dispositions"): the closed vocabulary of
/// `sdlc/policy/live-verification`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationDisposition {
    Pass,
    Fail,
    Blocked,
    #[serde(rename = "tier_0_skip")]
    Tier0Skip,
    HotfixDeferred,
}

impl VerificationDisposition {
    /// The disposition's name as `--verification` takes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Blocked => "blocked",
            Self::Tier0Skip => "tier_0_skip",
            Self::HotfixDeferred => "hotfix_deferred",
        }
    }

    /// Whether a current disposition of this kind admits handoff to
    /// integration (`delivery-cycle`, "Live verification disposition").
    pub fn admits_handoff(self) -> bool {
        matches!(self, Self::Pass | Self::Tier0Skip | Self::HotfixDeferred)
    }
}

impl std::fmt::Display for VerificationDisposition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A task execution's recorded result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskResult {
    Success,
    Error,
}

/// The admitted stamp facts and the evidence each binds (`stamps`,
/// "Mutation boundary" and "Stamp forms"; `approvals`, "Command
/// boundary"). Review rounds are not stored; they are counted from
/// verdict stamps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "fact", rename_all = "snake_case")]
pub enum StampFact {
    PreparationHeadReviewed {
        verdict: ReviewVerdict,
        head: CommitSha,
        report: ContentDigest,
    },
    /// `--verdict approve|needs_work --phase <preparation review>`.
    PreparationVerdict {
        phase: PreparationReview,
        verdict: ReviewVerdict,
        target: ContentDigest,
        report: ContentDigest,
    },
    /// `--verdict approve|changes_requested --phase build_review`.
    BuildVerdict {
        verdict: BuildVerdict,
        target: CommitSha,
        report: ContentDigest,
    },
    /// `--prd-approved` / `--task-approved` / `--irreversible-sign-off`
    /// (`--by human`, `--github-comment`, or owner removal of `needs-sign-off`).
    /// A carried approval retains its earlier source in the envelope and names
    /// the target it was carried from.
    Approval {
        gate: ApprovalGate,
        by: ApprovedBy,
        target: ContentDigest,
        carried_from: Option<ContentDigest>,
        /// An earlier peer approval's reasoning.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        /// Visible HTML-comment-stripped words from a GitHub approval comment.
        decision_words: Option<String>,
        /// Permalink URL of the GitHub approval comment.
        source_comment_url: Option<String>,
        /// Full writer set (author + editors) verified on the GitHub comment.
        writers: Option<Vec<String>>,
        /// GitHub label action identity for a comment-less one-click sign-off.
        source_action: Option<GitHubActionSource>,
    },
    /// `--intent-checked [--conversation <runtime:id>]`: the `input` version
    /// checked, with an explicitly observed originating conversation when given.
    IntentChecked {
        input: ContentDigest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<SessionRef>,
    },
    /// `--kickback --reason`. `invalidated_reviews` are the preparation
    /// reviews it invalidates (`<r>.cleared_by_substantive_drift`): the
    /// plan's review, the evidence a kickback returns to preparation.
    Kickback {
        reason: String,
        input: ContentDigest,
        invalidated_plan: Option<ContentDigest>,
        #[serde(default = "plan_review_only")]
        invalidated_reviews: Vec<PreparationReview>,
    },
    /// `--architecture-skipped <reason>`.
    ArchitectureSkipped { reason: String },
    /// `--diagnosis-settled`.
    DiagnosisSettled { diagnosis: ContentDigest },
    /// `--diagnosis-unresolved --reason` (also establishes the hold).
    DiagnosisUnresolved {
        diagnosis: ContentDigest,
        reason: String,
    },
    /// `--drift-reviewed <artifact> cosmetic|substantive <reason>`.
    DriftReviewed {
        artifact: ArtifactName,
        class: DriftClass,
        reason: String,
        examined: ContentDigest,
        /// The grounding current when the judgment was made: canonical head,
        /// referenced and owned snippet digests, dependency digests. Older
        /// stamps without it read as no grounding recorded.
        #[serde(default)]
        grounding: Grounding,
    },
    /// `--build-started`: the original base and approved plan digest.
    BuildStarted {
        base: CommitSha,
        plan: ContentDigest,
    },
    /// `--build-complete`: the stamped work-branch head.
    BuildComplete { head: CommitSha },
    RoleComplete {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<CommitSha>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<RoleName>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<CommitSha>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        artifacts: Vec<(ArtifactName, ContentDigest)>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        commits: Vec<CommitSha>,
    },
    /// `--deferrals-processed`: the deferrals artifact it covers.
    DeferralsProcessed { deferrals: ContentDigest },
    /// `--verification <disposition> [--follow-up <slug>]`: the exact
    /// candidate commit, the complete `verification-findings` report, and a
    /// hotfix deferral's tracked follow-up todo, kept by its durable
    /// identity with the slug it had when recorded (`stamps`,
    /// "Verification dispositions").
    VerificationDisposition {
        disposition: VerificationDisposition,
        commit: CommitSha,
        report: ContentDigest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow_up: Option<crate::work::TodoRef>,
    },
    /// `--finalize-ready`: the commit handed to integration.
    FinalizeReady { commit: CommitSha },
    /// `--task-firing-started`: the due occurrence.
    TaskFiringStarted { occurrence: Timestamp },
    /// `--task-outcome success|error [--reason]`.
    TaskOutcome {
        occurrence: Timestamp,
        result: TaskResult,
        reason: Option<String>,
    },
    /// An owner's plain-language change request on GitHub
    /// (`--request-changes <prd|task> --github-comment <comment-key>`): the
    /// gate's evidence then (when any), the visible comment text as `reason`
    /// and `decision_words`, and GitHub provenance.
    ChangesRequested {
        gate: ApprovalGate,
        target: Option<ContentDigest>,
        reason: String,
        decision_words: Option<String>,
        source_comment_url: Option<String>,
        writers: Option<Vec<String>>,
    },
    /// Internal stamp recorded atomically when `instrukt` places an automatic
    /// build-entry hold because `runner.autostart.work` is disabled for the
    /// todo's kind (`stamps`, "Automatic build-entry gate stamps").
    WorkGateHeld {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan: Option<ContentDigest>,
    },
    /// Internal stamp recorded atomically when `--release` or authorized GitHub
    /// `on-hold` removal clears a hold while an unmatched `WorkGateHeld` stamp
    /// stands (`stamps`, "Automatic build-entry gate stamps").
    WorkGateReleased {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan: Option<ContentDigest>,
    },
    /// `--irreversible <true|false> --reason <text>`: per-todo irreversibility
    /// classification recorded by preparation or review lanes (`stamps`,
    /// "Stamp forms").
    Irreversibility { irreversible: bool, reason: String },
    /// Internal stamp recorded idempotently when `--build-started` refuses a
    /// plan-less fast-tracked todo for missing irreversibility sign-off,
    /// marking it as waiting for human sign-off on `target` (`stamps`,
    /// "Automatic build-entry gate stamps").
    IrreversibilityWait { target: ContentDigest },
}

/// Canonical digest over the latest version of every present preparation
/// artifact in fixed order [`PREPARATION_ARTIFACTS`]; `None` when zero
/// preparation artifacts exist (`stamps`, "Preparation digest").
pub fn preparation_digest(artifacts: &[ArtifactHistory]) -> Option<ContentDigest> {
    let mut joined = String::new();
    for name in PREPARATION_ARTIFACTS {
        if let Some(version) = artifacts
            .iter()
            .find(|artifact| artifact.name.as_str() == name)
            .and_then(|artifact| artifact.versions.last())
        {
            joined.push_str(name);
            joined.push('=');
            joined.push_str(version.digest.as_str());
            joined.push('\n');
        }
    }
    (!joined.is_empty()).then(|| ContentDigest::of(&joined))
}

/// Maximum record sequence across the latest versions of
/// [`PREPARATION_ARTIFACTS`], or `0` when none exist.
pub fn latest_preparation_artifact_seq(artifacts: &[ArtifactHistory]) -> u64 {
    artifacts
        .iter()
        .filter(|artifact| PREPARATION_ARTIFACTS.contains(&artifact.name.as_str()))
        .filter_map(|artifact| artifact.versions.last().map(|version| version.sequence))
        .max()
        .unwrap_or(0)
}

/// The latest recorded irreversibility classification stamp, if any.
pub fn latest_irreversibility(stamps: &[StampRecord]) -> Option<(&StampRecord, bool, &str)> {
    stamps.iter().rev().find_map(|stamp| match &stamp.fact {
        StampFact::Irreversibility {
            irreversible,
            reason,
        } => Some((stamp, *irreversible, reason.as_str())),
        _ => None,
    })
}

/// Whether a current `IrreversibilityWait` stamp binds the todo's current
/// preparation digest and strictly follows its latest preparation artifact
/// version.
pub fn current_irreversibility_wait(stamps: &[StampRecord], artifacts: &[ArtifactHistory]) -> bool {
    let Some(prep_digest) = preparation_digest(artifacts) else {
        return false;
    };
    let latest_prep_seq = latest_preparation_artifact_seq(artifacts);
    stamps
        .iter()
        .rev()
        .find_map(|stamp| match &stamp.fact {
            StampFact::IrreversibilityWait { target } => Some((stamp.sequence, target)),
            _ => None,
        })
        .is_some_and(|(seq, target)| *target == prep_digest && seq > latest_prep_seq)
}

/// Latest stamp sequence invalidating `plan_review` (and any standing build
/// or work-gate release): either a `Kickback` whose `invalidated_reviews`
/// includes `PlanReview`, or a substantive `DriftReviewed` on `prd`,
/// `architecture`, or `implementation-plan`.
pub fn latest_plan_invalidation_seq(stamps: &[StampRecord]) -> Option<u64> {
    stamps
        .iter()
        .filter(|stamp| match &stamp.fact {
            StampFact::Kickback {
                invalidated_reviews,
                ..
            } => invalidated_reviews.contains(&PreparationReview::PlanReview),
            StampFact::DriftReviewed {
                artifact,
                class: DriftClass::Substantive,
                ..
            } => matches!(
                artifact.as_str(),
                artifact_names::PRD
                    | artifact_names::ARCHITECTURE
                    | artifact_names::IMPLEMENTATION_PLAN
            ),
            _ => false,
        })
        .map(|stamp| stamp.sequence)
        .max()
}

/// The record sequence of the initial adopted `input` artifact version
/// matching `adopted.input_digest`, if present.
pub fn adopted_entry_sequence(
    adopted: Option<&AdoptedContribution>,
    artifacts: &[ArtifactHistory],
) -> Option<u64> {
    let adopted = adopted?;
    artifacts
        .iter()
        .find(|artifact| artifact.name.as_str() == artifact_names::INPUT)
        .and_then(|artifact| {
            artifact
                .versions
                .iter()
                .find(|version| version.digest == adopted.input_digest)
        })
        .map(|version| version.sequence)
}

/// Whether `adopted` currently stands as the todo's initial work-phase entry
/// evidence (`project/instrukt/spec/domain/workflow`, "Entry with an adopted
/// contribution"): its adopted `input` version is still current and no newer
/// preparation artifact version, preparation review verdict, or plan
/// invalidation (`Kickback` or substantive `DriftReviewed`) has superseded it.
pub fn current_adopted_entry<'a>(
    adopted: Option<&'a AdoptedContribution>,
    stamps: &[StampRecord],
    artifacts: &[ArtifactHistory],
) -> Option<&'a AdoptedContribution> {
    let adopted = adopted?;
    let current_input = artifacts
        .iter()
        .find(|artifact| artifact.name.as_str() == artifact_names::INPUT)
        .and_then(|artifact| artifact.versions.last())?;
    if current_input.digest != adopted.input_digest {
        return None;
    }
    let entry_seq = current_input.sequence;
    if latest_preparation_artifact_seq(artifacts) > entry_seq {
        return None;
    }
    let latest_prep_stamp = stamps
        .iter()
        .filter(|stamp| {
            matches!(
                stamp.fact,
                StampFact::PreparationVerdict { .. } | StampFact::PreparationHeadReviewed { .. }
            )
        })
        .map(|stamp| stamp.sequence)
        .max()
        .unwrap_or(0);
    if latest_prep_stamp > entry_seq {
        return None;
    }
    if latest_plan_invalidation_seq(stamps).is_some_and(|inv| inv > entry_seq) {
        return None;
    }
    Some(adopted)
}

/// Whether recorded evidence places the todo in an active build phase:
/// its latest build stamp strictly follows the latest preparation artifact
/// version, preparation review verdict, and plan invalidation (`Kickback`
/// or substantive `DriftReviewed`).
pub fn in_active_build(stamps: &[StampRecord], artifacts: &[ArtifactHistory]) -> bool {
    let Some(latest_build) = stamps
        .iter()
        .filter(|stamp| {
            matches!(
                stamp.fact,
                StampFact::BuildStarted { .. }
                    | StampFact::BuildComplete { .. }
                    | StampFact::BuildVerdict { .. }
                    | StampFact::DeferralsProcessed { .. }
                    | StampFact::VerificationDisposition { .. }
                    | StampFact::FinalizeReady { .. }
            )
        })
        .map(|stamp| stamp.sequence)
        .max()
    else {
        return false;
    };
    let latest_prep_artifact = latest_preparation_artifact_seq(artifacts);
    let latest_prep_stamp = stamps
        .iter()
        .filter(|stamp| {
            matches!(
                stamp.fact,
                StampFact::PreparationVerdict { .. } | StampFact::PreparationHeadReviewed { .. }
            )
        })
        .map(|stamp| stamp.sequence)
        .max()
        .unwrap_or(0);
    let latest_invalidation = latest_plan_invalidation_seq(stamps).unwrap_or(0);
    latest_build > latest_prep_artifact
        && latest_build > latest_prep_stamp
        && latest_build > latest_invalidation
}

/// Whether an automatic build-entry hold has been explicitly released for
/// the current preparation evidence (no subsequent `WorkGateHeld`, strictly
/// after any plan invalidation, and bound to the current `implementation-plan`
/// digest or plan-less fast-track `input` version).
pub fn work_gate_released(stamps: &[StampRecord], artifacts: &[ArtifactHistory]) -> bool {
    let latest_gate = stamps.iter().rev().find(|stamp| {
        matches!(
            stamp.fact,
            StampFact::WorkGateHeld { .. } | StampFact::WorkGateReleased { .. }
        )
    });
    let Some(stamp) = latest_gate else {
        return false;
    };
    let StampFact::WorkGateReleased { plan } = &stamp.fact else {
        return false;
    };
    if latest_plan_invalidation_seq(stamps).is_some_and(|inv| stamp.sequence <= inv) {
        return false;
    }
    let current_version = |name: &str| {
        artifacts
            .iter()
            .find(|a| a.name.as_str() == name)
            .and_then(|a| a.versions.last())
    };
    match plan {
        Some(digest) => current_version(artifact_names::IMPLEMENTATION_PLAN)
            .is_some_and(|version| version.digest == *digest && stamp.sequence > version.sequence),
        None => {
            current_version(artifact_names::IMPLEMENTATION_PLAN).is_none()
                && current_version(artifact_names::INPUT)
                    .is_some_and(|version| stamp.sequence > version.sequence)
        }
    }
}

/// The held execution claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimRecord {
    /// The session holding it, when one does.
    pub session: Option<SessionRef>,
    pub at: Timestamp,
}

/// A session binding with the role it is recorded for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleBinding {
    pub role: RoleName,
    pub binding: SessionBinding,
    pub attempt: crate::work::Attempt,
}

impl RoleBinding {
    /// The worktree path the binding retained, if the runtime returned one.
    pub fn worktree(&self) -> Option<&PathBuf> {
        self.binding.worktree.as_ref()
    }
}

/// Where a dispatch hold came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldSource {
    /// An attributable GitHub hold-label action.
    #[serde(rename = "github")]
    GitHub,
    /// `instrukt todo create <slug> … --hold --reason … --needs-human <true|false>` or
    /// `instrukt todo update <slug> --hold --reason … --needs-human <true|false>`.
    Manual,
    /// Set by the runner or by a stamp that establishes one.
    Automatic,
}

/// A dispatch hold with its cause, whether it waits on a person, and the
/// provenance of both (`dependencies-and-holds`, "Session bindings, claims
/// and holds").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldRecord {
    pub source: HoldSource,
    pub reason: String,
    pub needs_human: bool,
    pub needs_human_by: Actor,
    pub needs_human_at: Timestamp,
    pub by: Actor,
    pub at: Timestamp,
}

/// One prerequisite after structural-holder expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prerequisite {
    /// A todo whose milestone gates the dependent; read its own evidence
    /// for its status and preparation.
    Todo(TodoSlug),
    /// A structural holder with no children: never satisfied by having
    /// none.
    EmptyHolder(TodoSlug),
    /// A structural holder that completed through its delivered children:
    /// satisfied on its durable identity even if its slug is reused.
    DeliveredHolder {
        id: crate::work::TodoId,
        slug: TodoSlug,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The disposition names are the record's and the command's wire form:
    /// a GitHub record written by one computer is read by another.
    #[test]
    fn dispositions_keep_their_recorded_names_and_only_three_admit_handoff() {
        use VerificationDisposition::{Blocked, Fail, HotfixDeferred, Pass, Tier0Skip};
        for (disposition, name, admits) in [
            (Pass, "pass", true),
            (Fail, "fail", false),
            (Blocked, "blocked", false),
            (Tier0Skip, "tier_0_skip", true),
            (HotfixDeferred, "hotfix_deferred", true),
        ] {
            let wire = serde_json::to_value(disposition).unwrap();
            assert_eq!(wire, serde_json::Value::from(name));
            assert_eq!(disposition.as_str(), name);
            assert_eq!(
                serde_json::from_value::<VerificationDisposition>(wire).unwrap(),
                disposition
            );
            assert_eq!(disposition.admits_handoff(), admits, "{name}");
        }
        assert!(serde_json::from_value::<VerificationDisposition>("skipped".into()).is_err());
    }

    fn test_stamp(fact: StampFact, sequence: u64) -> StampRecord {
        StampRecord {
            source_comment_key: None,
            fact,
            at: Timestamp::from_second(1_800_000_000 + sequence as i64).unwrap(),
            actor: Actor::Person { name: "dev".into() },
            model: None,
            eval_fingerprint: None,
            role: None,
            human_involved: None,
            sequence,
            model_provenance: ModelProvenance::OutsideSession,
        }
    }

    fn test_artifact(name: &str, content: &str, sequence: u64) -> ArtifactHistory {
        ArtifactHistory {
            name: ArtifactName::new(name),
            versions: vec![ArtifactVersion {
                digest: ContentDigest::of(content),
                writer: Actor::Person { name: "dev".into() },
                created: Timestamp::from_second(1_800_000_000 + sequence as i64).unwrap(),
                derived_from: Vec::new(),
                sequence,
                grounding: Grounding::default(),
            }],
        }
    }

    #[test]
    fn in_active_build_is_true_after_build_started_without_later_invalidation() {
        let artifacts = vec![
            test_artifact(artifact_names::INPUT, "intent", 1),
            test_artifact(artifact_names::IMPLEMENTATION_PLAN, "plan v1", 2),
        ];
        let stamps = vec![test_stamp(
            StampFact::BuildStarted {
                base: CommitSha::parse(&"a".repeat(40)).unwrap(),
                plan: ContentDigest::of("plan v1"),
            },
            3,
        )];
        assert!(in_active_build(&stamps, &artifacts));
    }

    #[test]
    fn kickback_immediately_exits_active_build_before_new_plan_lands() {
        let artifacts = vec![
            test_artifact(artifact_names::INPUT, "intent", 1),
            test_artifact(artifact_names::IMPLEMENTATION_PLAN, "plan v1", 2),
        ];
        let stamps = vec![
            test_stamp(
                StampFact::BuildStarted {
                    base: CommitSha::parse(&"a".repeat(40)).unwrap(),
                    plan: ContentDigest::of("plan v1"),
                },
                3,
            ),
            test_stamp(
                StampFact::Kickback {
                    reason: "replan".into(),
                    input: ContentDigest::of("intent"),
                    invalidated_plan: Some(ContentDigest::of("plan v1")),
                    invalidated_reviews: plan_review_only(),
                },
                4,
            ),
        ];
        assert_eq!(latest_plan_invalidation_seq(&stamps), Some(4));
        assert!(!in_active_build(&stamps, &artifacts));
    }

    #[test]
    fn work_gate_released_matches_planned_digest_and_invalidates_on_substantive_drift() {
        let plan_digest = ContentDigest::of("plan v1");
        let artifacts = vec![
            test_artifact(artifact_names::INPUT, "intent", 1),
            test_artifact(artifact_names::IMPLEMENTATION_PLAN, "plan v1", 2),
        ];
        let mut stamps = vec![
            test_stamp(
                StampFact::WorkGateHeld {
                    plan: Some(plan_digest.clone()),
                },
                3,
            ),
            test_stamp(
                StampFact::WorkGateReleased {
                    plan: Some(plan_digest.clone()),
                },
                4,
            ),
        ];
        assert!(work_gate_released(&stamps, &artifacts));

        stamps.push(test_stamp(
            StampFact::DriftReviewed {
                artifact: ArtifactName::new(artifact_names::IMPLEMENTATION_PLAN),
                class: DriftClass::Substantive,
                reason: "upstream shifted".into(),
                examined: plan_digest,
                grounding: Grounding::default(),
            },
            5,
        ));
        assert_eq!(latest_plan_invalidation_seq(&stamps), Some(5));
        assert!(!work_gate_released(&stamps, &artifacts));
    }

    #[test]
    fn work_gate_released_supports_fast_track_without_implementation_plan() {
        let artifacts = vec![test_artifact(artifact_names::INPUT, "quick fix", 1)];
        let stamps = vec![
            test_stamp(StampFact::WorkGateHeld { plan: None }, 2),
            test_stamp(StampFact::WorkGateReleased { plan: None }, 3),
        ];
        assert!(work_gate_released(&stamps, &artifacts));
    }

    #[test]
    fn work_gate_stamps_round_trip_through_json() {
        let held = StampFact::WorkGateHeld {
            plan: Some(ContentDigest::of("plan")),
        };
        let released = StampFact::WorkGateReleased { plan: None };
        for fact in [held, released] {
            let wire = serde_json::to_value(&fact).unwrap();
            assert_eq!(serde_json::from_value::<StampFact>(wire).unwrap(), fact);
        }
    }

    #[test]
    fn preparation_digest_is_order_independent_and_ignores_build_lane_artifacts() {
        assert_eq!(preparation_digest(&[]), None);
        let input = test_artifact(artifact_names::INPUT, "intent v1", 1);
        let prd = test_artifact(artifact_names::PRD, "prd v1", 2);
        let arch = test_artifact(artifact_names::ARCHITECTURE, "arch v1", 3);
        let plan = test_artifact(artifact_names::IMPLEMENTATION_PLAN, "plan v1", 4);

        let forward = preparation_digest(&[input.clone(), prd.clone(), arch.clone(), plan.clone()])
            .expect("digest");
        let reversed =
            preparation_digest(&[plan.clone(), arch.clone(), prd.clone(), input.clone()])
                .expect("digest");
        assert_eq!(forward, reversed);

        // Build-lane artifacts leave preparation_digest unchanged.
        let with_build_artifacts = preparation_digest(&[
            input.clone(),
            prd.clone(),
            arch.clone(),
            plan.clone(),
            test_artifact(artifact_names::REVIEW_FINDINGS, "findings", 5),
            test_artifact(artifact_names::VERIFICATION_FINDINGS, "verify", 6),
            test_artifact(artifact_names::DEFERRALS, "defer", 7),
            test_artifact(artifact_names::LOG, "log entry", 8),
        ])
        .expect("digest");
        assert_eq!(with_build_artifacts, forward);

        // Changing any preparation artifact changes preparation_digest.
        let revised_plan = test_artifact(artifact_names::IMPLEMENTATION_PLAN, "plan v2", 9);
        let after_change = preparation_digest(&[input, prd, arch, revised_plan]).expect("digest");
        assert_ne!(after_change, forward);
    }

    #[test]
    fn current_irreversibility_wait_invalidates_even_when_content_reverts_to_v1() {
        let mut input = test_artifact(artifact_names::INPUT, "intent v1", 1);
        let prep_v1 = preparation_digest(std::slice::from_ref(&input)).unwrap();
        let stamps = vec![test_stamp(
            StampFact::IrreversibilityWait {
                target: prep_v1.clone(),
            },
            2,
        )];
        assert!(current_irreversibility_wait(
            &stamps,
            std::slice::from_ref(&input)
        ));

        // Revise to v2 (sequence 3): digest no longer matches.
        input.versions.push(ArtifactVersion {
            digest: ContentDigest::of("intent v2"),
            writer: Actor::Person { name: "dev".into() },
            created: Timestamp::from_second(1_800_000_003).unwrap(),
            derived_from: Vec::new(),
            sequence: 3,
            grounding: Grounding::default(),
        });
        assert!(!current_irreversibility_wait(
            &stamps,
            std::slice::from_ref(&input)
        ));

        // Revert content back to v1 (sequence 4): digest matches again, but sequence guard still invalidates wait.
        input.versions.push(ArtifactVersion {
            digest: ContentDigest::of("intent v1"),
            writer: Actor::Person { name: "dev".into() },
            created: Timestamp::from_second(1_800_000_004).unwrap(),
            derived_from: Vec::new(),
            sequence: 4,
            grounding: Grounding::default(),
        });
        assert_eq!(
            preparation_digest(std::slice::from_ref(&input)).as_ref(),
            Some(&prep_v1)
        );
        assert!(!current_irreversibility_wait(&stamps, &[input]));
    }

    #[test]
    fn approval_and_irreversibility_facts_round_trip_with_explicit_source_action() {
        let local_approval = StampFact::Approval {
            gate: ApprovalGate::Irreversibility,
            by: ApprovedBy::Human,
            target: ContentDigest::of("prep"),
            carried_from: None,
            reasoning: None,
            decision_words: None,
            source_comment_url: None,
            writers: None,
            source_action: None,
        };
        let local_wire = serde_json::to_value(&local_approval).unwrap();
        assert!(
            local_wire
                .as_object()
                .unwrap()
                .contains_key("source_action")
        );
        assert!(local_wire["source_action"].is_null());
        assert_eq!(
            serde_json::from_value::<StampFact>(local_wire).unwrap(),
            local_approval
        );

        let with_action = StampFact::Approval {
            gate: ApprovalGate::Irreversibility,
            by: ApprovedBy::Human,
            target: ContentDigest::of("prep"),
            carried_from: None,
            reasoning: None,
            decision_words: None,
            source_comment_url: None,
            writers: None,
            source_action: Some(GitHubActionSource {
                issue: 42,
                action_id: 9001,
                label: "needs-sign-off".into(),
                event: "unlabeled".into(),
            }),
        };
        for fact in [
            with_action,
            StampFact::Irreversibility {
                irreversible: true,
                reason: "drops legacy column".into(),
            },
            StampFact::IrreversibilityWait {
                target: ContentDigest::of("prep"),
            },
        ] {
            let wire = serde_json::to_value(&fact).unwrap();
            assert_eq!(serde_json::from_value::<StampFact>(wire).unwrap(), fact);
        }
    }
}
