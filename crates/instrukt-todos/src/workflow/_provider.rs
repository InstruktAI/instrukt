//! Pure factual ledger over a todo's recorded evidence and observed
//! repository state (`docs/project/spec/domain/workflow.md`).
//!
//! No transition table, no state-machine routing: this module derives only
//! current facts (workspace/git state, active attempt lock, artifact currency
//! and drift, review findings currency, human approval gate status, and
//! integration review readiness).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use instrukt_core::config::AutostartPhase;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_runner::interfaces::{AssignmentKind, Lane, TodoKind};
use serde::{Deserialize, Serialize};

use crate::evidence::{
    Actor, ApprovalGate, ApprovedBy, ArtifactVersion, BuildVerdict, ContentDigest,
    DependencyDigest, DriftClass, PreparationReview, Prerequisite, ReviewVerdict, RoleBinding,
    StampFact, StampRecord, TodoEvidence, TodoStatus, VerificationDisposition, artifact_names,
    upstream_of,
};

/// Each artifact with a drift classification.
pub(crate) const DRIFT_ARTIFACTS: [&str; 3] = [
    artifact_names::PRD,
    artifact_names::ARCHITECTURE,
    artifact_names::IMPLEMENTATION_PLAN,
];

/// Where one prerequisite stands, read from its own evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrerequisiteStanding {
    Delivered,
    Undelivered,
    /// A structural holder with no children: never satisfied by having none.
    EmptyHolder,
    /// The record no longer has the todo.
    NotFound,
}

/// Whether a referenced path changed on the canonical branch since grounding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CodeChange {
    #[default]
    Unchanged,
    Changed,
    Uncomparable,
}

/// What a version's recorded grounding shows now (`artifact-currency`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GroundingChange {
    pub code: CodeChange,
    pub snippets: bool,
    pub dependencies: bool,
    /// Incomplete provenance (such as a missing referenced snippet) requires
    /// a drift judgment. A referenced path missing at the canonical head is
    /// unresolved if it existed at the recorded head or that head is absent
    /// or unreadable. Absence at both heads establishes a planned creation.
    pub unresolved: bool,
}

impl GroundingChange {
    fn changed(self) -> bool {
        self.code != CodeChange::Unchanged || self.snippets || self.dependencies
    }

    fn drifted(self) -> bool {
        self.changed() || self.unresolved
    }
}

/// The assignment worktree, while it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorktreeObservation {
    pub clean: bool,
    pub head: Option<CommitSha>,
}

/// What the repository says, observed for this call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Observations {
    pub worktree: Option<WorktreeObservation>,
    pub worktree_path: Option<PathBuf>,
    pub branch_head: Option<CommitSha>,
    pub remote_head: Option<CommitSha>,
    pub commit_writers: BTreeSet<String>,
    pub grounding: BTreeMap<String, GroundingChange>,
    pub judged_grounding: BTreeMap<String, GroundingChange>,
}

/// Drift classification for a tracked artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftStatus {
    Fresh,
    Pending,
    Cosmetic,
    Substantive,
}

impl DriftStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Pending => "pending",
            Self::Cosmetic => "cosmetic",
            Self::Substantive => "substantive",
        }
    }
}

/// Exact-SHA binding status of the latest build review verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildReviewBinding {
    ExactTarget,
    TodoChanged,
    ReportChanged,
    Unbound,
    Undetermined,
}

impl BuildReviewBinding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExactTarget => "exact_target",
            Self::TodoChanged => "todo_changed",
            Self::ReportChanged => "report_changed",
            Self::Unbound => "unbound",
            Self::Undetermined => "undetermined",
        }
    }
}

/// Whether the latest verification disposition still binds the current
/// worktree head and `verification-findings` report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationBinding {
    Current,
    StaleCommit,
    StaleReport,
}

impl VerificationBinding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::StaleCommit => "stale_commit",
            Self::StaleReport => "stale_report",
        }
    }
}

/// Status of a human approval gate (the PRD's, the task plan's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ApprovalStatus {
    NotRequired,
    Pending {
        approver: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        target_digest: Option<ContentDigest>,
    },
    Approved {
        by: ApprovedBy,
        target_digest: ContentDigest,
    },
}

/// Status of the independent exact-SHA handoff gate for integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IntegrateGateStatus {
    Ready {
        commit: CommitSha,
        finalize_stamped: bool,
    },
    Blocked {
        reasons: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceFact {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<PathBuf>,
    pub worktree_exists: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_clean: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_head: Option<CommitSha>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_head: Option<CommitSha>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_head: Option<CommitSha>,
    pub pushed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptFact {
    pub role: RoleName,
    pub attempt: u64,
    pub assignment: AssignmentKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_head: Option<CommitSha>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_head: Option<CommitSha>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactFact {
    pub name: String,
    pub versions: usize,
    pub current_digest: ContentDigest,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drift: Option<DriftStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFact {
    pub phase: String,
    pub verdict: ReviewVerdict,
    pub target_digest: ContentDigest,
    pub report_digest: ContentDigest,
    pub current: bool,
    pub open_findings: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildReviewFact {
    pub verdict: BuildVerdict,
    pub target_commit: CommitSha,
    pub report_digest: ContentDigest,
    pub reviewer: String,
    pub independent: bool,
    pub binding: BuildReviewBinding,
    pub open_findings: bool,
}

/// The latest verification disposition, as the ledger reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationFact {
    pub disposition: VerificationDisposition,
    pub commit: CommitSha,
    pub report_digest: ContentDigest,
    pub recorder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<RoleName>,
    /// A hotfix deferral's follow-up todo, as recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<crate::work::TodoRef>,
    pub binding: VerificationBinding,
    pub admits_handoff: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrerequisiteFact {
    pub slug: TodoSlug,
    pub standing: PrerequisiteStanding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrreversibilityFact {
    pub irreversible: bool,
    pub reason: String,
    pub by: String,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatesFact {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_workspace_attempt: Option<String>,
    pub prd_approval: ApprovalStatus,
    pub task_approval: ApprovalStatus,
    pub irreversibility_sign_off: ApprovalStatus,
    pub integrate_review_gate: IntegrateGateStatus,
}

/// Complete factual ledger for one todo: zero routing decisions, pure
/// observable facts over the record, worktree, and three integrity gates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoLedger {
    pub project: ProjectSlug,
    pub slug: TodoSlug,
    pub kind: TodoKind,
    pub status: TodoStatus,
    pub claimed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claim_session: Option<SessionRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold_needs_human: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery_commit: Option<CommitSha>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub irreversibility: Option<IrreversibilityFact>,
    pub workspace: WorkspaceFact,
    pub active_attempts: Vec<AttemptFact>,
    pub artifacts: Vec<ArtifactFact>,
    pub preparation_reviews: Vec<ReviewFact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_review: Option<BuildReviewFact>,
    pub deferrals_open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification: Option<VerificationFact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finalize_ready_commit: Option<CommitSha>,
    pub prerequisites: Vec<PrerequisiteFact>,
    pub prerequisites_satisfied: bool,
    pub gates: GatesFact,
}

impl TodoLedger {
    /// Compact, scannable factual ledger text for orchestrators and humans.
    pub fn render_text(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "todo: {} ({}) [{} · {}]",
            self.slug,
            self.project,
            self.kind,
            status_word(self.status)
        ));
        lines.push(match (&self.claimed, &self.claim_session) {
            (true, Some(session)) => format!("claim: held by {session}"),
            (true, None) => "claim: held (runner)".to_owned(),
            (false, _) => "claim: unclaimed".to_owned(),
        });
        if let Some(reason) = &self.hold_reason {
            let waits = match self.hold_needs_human {
                Some(true) => " (waits on person)",
                Some(false) => " (waits on condition)",
                None => "",
            };
            lines.push(format!("hold: {reason}{waits}"));
        }
        if let Some(commit) = &self.delivery_commit {
            lines.push(format!("delivered: {commit}"));
        }
        if let Some(irr) = &self.irreversibility {
            lines.push(format!(
                "irreversible: {} ({}; by {} #{})",
                irr.irreversible, irr.reason, irr.by, irr.sequence
            ));
        }

        // Workspace / git state
        lines.push("workspace:".to_owned());
        if let Some(branch) = &self.workspace.branch {
            lines.push(format!("  branch: {branch}"));
        }
        if let Some(path) = &self.workspace.worktree_path {
            let clean = match self.workspace.worktree_clean {
                Some(true) => "clean",
                Some(false) => "dirty",
                None => "absent",
            };
            lines.push(format!("  worktree: {} ({clean})", path.display()));
        } else {
            lines.push("  worktree: none".to_owned());
        }
        if let Some(head) = &self.workspace.worktree_head {
            lines.push(format!("  worktree head: {head}"));
        }
        if let Some(head) = &self.workspace.branch_head {
            lines.push(format!("  branch head: {head}"));
        }
        if let Some(head) = &self.workspace.remote_head {
            lines.push(format!(
                "  remote head: {head} ({})",
                if self.workspace.pushed {
                    "in sync"
                } else {
                    "behind local"
                }
            ));
        }

        // Active attempts (Invariant 1)
        if !self.active_attempts.is_empty() {
            lines.push("active attempts:".to_owned());
            for a in &self.active_attempts {
                let who = a
                    .session
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "pending bind".to_owned());
                lines.push(format!(
                    "  {}/{} ({:?}): {who}",
                    a.role, a.attempt, a.assignment
                ));
            }
        }

        // Artifacts & drift
        lines.push("artifacts:".to_owned());
        if self.artifacts.is_empty() {
            lines.push("  none".to_owned());
        } else {
            for a in &self.artifacts {
                let drift = a
                    .drift
                    .map(|d| format!(" [drift: {}]", d.as_str()))
                    .unwrap_or_default();
                lines.push(format!(
                    "  {} (v{}): {}{drift}",
                    a.name, a.versions, a.current_digest
                ));
            }
        }

        // Reviews & open findings
        lines.push("reviews:".to_owned());
        if self.preparation_reviews.is_empty() && self.build_review.is_none() {
            lines.push("  none".to_owned());
        } else {
            for r in &self.preparation_reviews {
                let state = if r.current { "current" } else { "stale" };
                let findings = if r.open_findings {
                    " [open findings]"
                } else {
                    ""
                };
                lines.push(format!(
                    "  {}: {} ({state}; target {}, report {}){findings}",
                    r.phase,
                    review_verdict_word(r.verdict),
                    r.target_digest,
                    r.report_digest
                ));
            }
            if let Some(b) = &self.build_review {
                let ind = if b.independent {
                    "independent"
                } else {
                    "NOT independent"
                };
                let findings = if b.open_findings {
                    " [open findings]"
                } else {
                    ""
                };
                lines.push(format!(
                    "  build_review: {} ({}, {ind}, commit {}, report {}, by {}){findings}",
                    build_verdict_word(b.verdict),
                    b.binding.as_str(),
                    b.target_commit,
                    b.report_digest,
                    b.reviewer
                ));
            }
        }
        if self.deferrals_open {
            lines.push("deferrals: unprocessed".to_owned());
        }
        if let Some(v) = &self.verification {
            let role = v
                .role
                .as_ref()
                .map(|r| format!(" as {r}"))
                .unwrap_or_default();
            let follow_up = v
                .follow_up
                .as_ref()
                .map(|t| format!(", follow-up {} ({})", t.slug, t.id))
                .unwrap_or_default();
            lines.push(format!(
                "verification: {} ({}, commit {}, report {}, by {}{role}{follow_up})",
                v.disposition,
                v.binding.as_str(),
                v.commit,
                v.report_digest,
                v.recorder
            ));
        }
        if let Some(commit) = &self.finalize_ready_commit {
            lines.push(format!("finalize_ready: {commit}"));
        }

        // Prerequisites
        if !self.prerequisites.is_empty() {
            let items: Vec<String> = self
                .prerequisites
                .iter()
                .map(|p| format!("{} ({})", p.slug, standing_word(p.standing)))
                .collect();
            lines.push(format!(
                "prerequisites ({}): {}",
                if self.prerequisites_satisfied {
                    "satisfied"
                } else {
                    "blocked"
                },
                items.join(", ")
            ));
        }

        // Three hard integrity gates
        lines.push("gates:".to_owned());
        lines.push(match &self.gates.active_workspace_attempt {
            Some(holder) => format!("  interference lock: locked by {holder}"),
            None => "  interference lock: free".to_owned(),
        });
        lines.push(format!(
            "  prd approval: {}",
            render_approval(&self.gates.prd_approval)
        ));
        if self.kind == TodoKind::Task {
            lines.push(format!(
                "  task approval: {}",
                render_approval(&self.gates.task_approval)
            ));
        }
        if self.gates.irreversibility_sign_off != ApprovalStatus::NotRequired {
            lines.push(format!(
                "  irreversibility sign-off: {}",
                render_approval(&self.gates.irreversibility_sign_off)
            ));
        }
        match &self.gates.integrate_review_gate {
            IntegrateGateStatus::Ready {
                commit,
                finalize_stamped,
            } => {
                let handoff = if *finalize_stamped {
                    "finalized for integrate"
                } else {
                    "ready to stamp --finalize-ready"
                };
                lines.push(format!("  handoff gate: ready ({commit}; {handoff})"));
            }
            IntegrateGateStatus::Blocked { reasons } => {
                lines.push(format!("  handoff gate: blocked ({})", reasons.join("; ")));
            }
        }

        lines.join("\n") + "\n"
    }
}

fn render_approval(status: &ApprovalStatus) -> String {
    match status {
        ApprovalStatus::NotRequired => "not required".to_owned(),
        ApprovalStatus::Pending {
            approver,
            target_digest: Some(digest),
        } => format!("pending {approver} approval (target {digest})"),
        ApprovalStatus::Pending {
            approver,
            target_digest: None,
        } => format!("pending {approver} approval (no artifact yet)"),
        ApprovalStatus::Approved { by, target_digest } => {
            let who = match by {
                ApprovedBy::Human => "human",
                ApprovedBy::Peer => "peer",
            };
            format!("approved by {who} ({target_digest})")
        }
    }
}

fn status_word(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Active => "active",
        TodoStatus::Iceboxed => "iceboxed",
        TodoStatus::StructuralHolder => "structural_holder",
        TodoStatus::Delivered => "delivered",
        TodoStatus::Removed => "removed",
    }
}

fn standing_word(standing: PrerequisiteStanding) -> &'static str {
    match standing {
        PrerequisiteStanding::Delivered => "delivered",
        PrerequisiteStanding::Undelivered => "undelivered",
        PrerequisiteStanding::EmptyHolder => "empty_holder",
        PrerequisiteStanding::NotFound => "not_found",
    }
}

fn review_verdict_word(v: ReviewVerdict) -> &'static str {
    match v {
        ReviewVerdict::Approve => "approve",
        ReviewVerdict::NeedsWork => "needs_work",
    }
}

fn build_verdict_word(v: BuildVerdict) -> &'static str {
    match v {
        BuildVerdict::Approve => "approve",
        BuildVerdict::ChangesRequested => "changes_requested",
    }
}

/// Select the todo's active or recorded workspace binding. A reservation
/// without a session places nothing yet, so it never replaces a workspace
/// that is there.
pub(crate) fn selected_workspace(evidence: &TodoEvidence) -> Option<&RoleBinding> {
    if evidence.status == TodoStatus::Delivered {
        return None;
    }
    if let Some(active) = evidence.bindings.iter().rev().find(|b| {
        b.session.is_some()
            && b.attempt.lane == Some(Lane::Work)
            && b.attempt.branch.is_some()
            && b.attempt.released_at.is_none()
    }) {
        return Some(active);
    }
    evidence.bindings.iter().rev().find(|b| {
        b.attempt.assignment == AssignmentKind::Driver
            && b.attempt.lane == Some(Lane::Work)
            && b.worktree.is_some()
    })
}

/// An independent reviewer is a session separate from the claimant, drivers,
/// and sessions whose Git or workspace evidence shows they wrote the change.
pub(crate) fn is_independent_reviewer(
    evidence: &TodoEvidence,
    reviewer: &Actor,
    commit_writers: &BTreeSet<String>,
) -> bool {
    let Actor::Session(session) = reviewer else {
        return false;
    };
    evidence
        .claim
        .as_ref()
        .and_then(|claim| claim.session.as_ref())
        != Some(session)
        && !commit_writers.contains(&session.to_string())
        && !evidence.bindings.iter().any(|binding| {
            let attempt = &binding.attempt;
            let moved_head = attempt
                .completed_head
                .as_ref()
                .or(attempt.failure_head.as_ref());
            binding.session.as_ref() == Some(session)
                && (attempt.assignment == AssignmentKind::Driver
                    || (moved_head.is_some() && moved_head != attempt.base_head.as_ref()))
        })
}

/// All retained `prd` version writer sessions on the todo, used to enforce
/// reviewer independence for `prd_review` verdicts (`preparation`,
/// `artifact-currency`).
fn prd_writer_sessions(evidence: &TodoEvidence) -> BTreeSet<String> {
    evidence
        .artifacts
        .iter()
        .find(|a| a.name.as_str() == artifact_names::PRD)
        .into_iter()
        .flat_map(|a| a.versions.iter())
        .filter_map(|v| match &v.writer {
            Actor::Session(session) => Some(session.to_string()),
            _ => None,
        })
        .collect()
}

/// Whether `reviewer` is an independent `prd_review` reviewer: an agent
/// session distinct from the claimant, drivers, retained `prd` writers, and
/// any session that moved the workspace head.
pub(crate) fn is_independent_prd_reviewer(evidence: &TodoEvidence, reviewer: &Actor) -> bool {
    let writers = prd_writer_sessions(evidence);
    is_independent_reviewer(evidence, reviewer, &writers)
}

/// Evaluates whether the latest `prd_review` verdict is a current,
/// independent approval of the current `prd` and `prd-review-findings`
/// versions, uninvalidated and in strict version-sequence order.
pub(crate) fn current_prd_review(evidence: &TodoEvidence) -> Result<&StampRecord, &'static str> {
    let ledger = Ledger::new(evidence);
    let Some(prd_ver) = ledger.current_version(artifact_names::PRD) else {
        return Err("the todo has no `prd` artifact");
    };
    let invalidated_seq =
        crate::evidence::latest_invalidation_seq(&evidence.stamps, PreparationReview::PrdReview);
    if invalidated_seq.is_some_and(|inv| prd_ver.sequence <= inv) {
        return Err("a substantive drift judgment invalidated the `prd` until it is rewritten");
    }
    let Some((stamp, verdict, target, report)) =
        evidence.stamps.iter().rev().find_map(|s| match &s.fact {
            StampFact::PreparationVerdict {
                phase: PreparationReview::PrdReview,
                verdict,
                target,
                report,
            } => Some((s, *verdict, target, report)),
            _ => None,
        })
    else {
        return Err("no `prd_review` verdict is recorded");
    };
    if invalidated_seq.is_some_and(|inv| stamp.sequence <= inv) {
        return Err("a later kickback or substantive drift invalidated the review");
    }
    if verdict != ReviewVerdict::Approve {
        return Err("the latest review did not approve");
    }
    if target != &prd_ver.digest || prd_ver.sequence >= stamp.sequence {
        return Err("the latest review judged other evidence");
    }
    let findings_current = ledger
        .current_version(artifact_names::PRD_REVIEW_FINDINGS)
        .is_some_and(|fv| &fv.digest == report && fv.sequence < stamp.sequence);
    if !findings_current {
        return Err("its findings have changed since the review");
    }
    if !is_independent_prd_reviewer(evidence, &stamp.actor) {
        return Err(
            "the latest `prd_review` verdict was not recorded by an independent reviewer session",
        );
    }
    Ok(stamp)
}

/// Pure ledger view over a todo's evidence.
struct Ledger<'e> {
    evidence: &'e TodoEvidence,
}

impl<'e> Ledger<'e> {
    fn new(evidence: &'e TodoEvidence) -> Self {
        Self { evidence }
    }

    fn history(&self, name: &str) -> Option<&'e [ArtifactVersion]> {
        self.evidence
            .artifacts
            .iter()
            .find(|a| a.name.as_str() == name)
            .map(|a| a.versions.as_slice())
    }

    fn current(&self, name: &str) -> Option<&'e ContentDigest> {
        self.history(name)?.last().map(|v| &v.digest)
    }

    fn current_version(&self, name: &str) -> Option<&'e ArtifactVersion> {
        self.history(name)?.last()
    }

    fn at(&self, stamp_index: usize) -> Option<u64> {
        self.evidence.stamps.get(stamp_index).map(|s| s.sequence)
    }

    fn latest_at<T>(&self, mut pick: impl FnMut(&'e StampFact) -> Option<T>) -> Option<(usize, T)> {
        self.evidence
            .stamps
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, s)| pick(&s.fact).map(|v| (i, v)))
    }

    fn latest_invalidation(&self, phase: PreparationReview) -> Option<usize> {
        let seq = crate::evidence::latest_invalidation_seq(&self.evidence.stamps, phase)?;
        self.evidence
            .stamps
            .iter()
            .rposition(|stamp| stamp.sequence == seq)
    }
}

/// The latest human approval of `gate` bound to the current `artifact`,
/// returning its stamp sequence alongside attribution and target digest,
/// unless a later invalidation at `revoked` cleared it. A peer approval
/// recorded earlier satisfies no gate.
fn current_approval_with_seq<'e>(
    ledger: &Ledger<'e>,
    gate: ApprovalGate,
    artifact: &str,
    revoked: Option<usize>,
) -> Option<(u64, ApprovedBy, &'e ContentDigest)> {
    let (position, (by, target)) = ledger.latest_at(|fact| match fact {
        StampFact::Approval {
            gate: stamped,
            by,
            target,
            ..
        } if *stamped == gate && *by == ApprovedBy::Human => Some((*by, target)),
        _ => None,
    })?;
    if revoked.is_some_and(|revoked| revoked > position) {
        return None;
    }
    let at = ledger.at(position)?;
    let approved_current = ledger
        .history(artifact)
        .and_then(|versions| versions.last())
        .is_some_and(|version| version.sequence < at);
    approved_current.then_some((at, by, target))
}

/// The latest human approval of `gate` bound to the current `artifact`,
/// unless a later invalidation at `revoked` cleared it. A peer approval
/// recorded earlier satisfies no gate.
fn current_approval<'e>(
    ledger: &Ledger<'e>,
    gate: ApprovalGate,
    artifact: &str,
    revoked: Option<usize>,
) -> Option<(ApprovedBy, &'e ContentDigest)> {
    let (_, by, target) = current_approval_with_seq(ledger, gate, artifact, revoked)?;
    Some((by, target))
}

/// The current human PRD approval when backed by a standing current
/// independent approving `prd_review` verdict that strictly precedes the
/// approval in record order.
fn current_prd_approval(evidence: &TodoEvidence) -> Option<(ApprovedBy, &ContentDigest)> {
    let review = current_prd_review(evidence).ok()?;
    let ledger = Ledger::new(evidence);
    let prd = ledger.current(artifact_names::PRD)?;
    let revoked = ledger.latest_invalidation(PreparationReview::PrdReview);
    let (approval_seq, by, target) =
        current_approval_with_seq(&ledger, ApprovalGate::Prd, artifact_names::PRD, revoked)?;
    (target == prd && approval_seq > review.sequence).then_some((by, target))
}

/// Whether the todo's PRD approval invariant is satisfied. Features and any
/// todo carrying a `prd` artifact require both a current independent
/// approving `prd_review` verdict and a subsequent human approval bound to
/// the current `prd` version.
pub fn prd_approval_satisfied(evidence: &TodoEvidence) -> bool {
    let ledger = Ledger::new(evidence);
    let requires_prd =
        evidence.kind == TodoKind::Feature || ledger.current(artifact_names::PRD).is_some();
    if !requires_prd {
        return true;
    }
    current_prd_approval(evidence).is_some()
}

/// Returns the current `prd` digest when an active todo has a standing
/// current independent approving `prd_review` verdict and still awaits a
/// subsequent human PRD approval (shared by `waiting_for_human_approval`
/// and GitHub issue `**Awaiting approval:** prd` reflection).
pub(crate) fn prd_waiting_for_human_approval(evidence: &TodoEvidence) -> Option<ContentDigest> {
    if evidence.status != TodoStatus::Active {
        return None;
    }
    current_prd_review(evidence).ok()?;
    if current_prd_approval(evidence).is_some() {
        return None;
    }
    Ledger::new(evidence).current(artifact_names::PRD).cloned()
}

/// The currently human-approved `task-plan` version identity (digest and
/// record sequence), or `None` when the task has no current human approval
/// covering its latest `task-plan` version.
pub fn authorized_task_plan(
    evidence: &TodoEvidence,
) -> Option<instrukt_runner::interfaces::AuthorizedTaskPlan> {
    if evidence.kind != TodoKind::Task {
        return None;
    }
    let ledger = Ledger::new(evidence);
    let version = ledger.history(artifact_names::TASK_PLAN)?.last()?;
    let (_, target) =
        current_approval(&ledger, ApprovalGate::Task, artifact_names::TASK_PLAN, None)?;
    (target == &version.digest).then(|| instrukt_runner::interfaces::AuthorizedTaskPlan {
        digest: version.digest.to_string(),
        sequence: version.sequence,
    })
}

/// Whether a task todo's task-plan approval invariant is satisfied: a human
/// approval bound to the current `task-plan` version.
pub fn task_approval_satisfied(evidence: &TodoEvidence) -> bool {
    if evidence.kind != TodoKind::Task {
        return true;
    }
    authorized_task_plan(evidence).is_some()
}

/// The latest human irreversibility sign-off bound to the current preparation
/// digest and strictly following the latest preparation artifact version.
pub fn current_irreversibility_sign_off(
    evidence: &TodoEvidence,
) -> Option<(ApprovedBy, ContentDigest)> {
    let prep_digest = crate::evidence::preparation_digest(&evidence.artifacts)?;
    let latest_prep_seq = crate::evidence::latest_preparation_artifact_seq(&evidence.artifacts);
    evidence
        .stamps
        .iter()
        .rev()
        .find_map(|stamp| match &stamp.fact {
            StampFact::Approval {
                gate: ApprovalGate::Irreversibility,
                by: ApprovedBy::Human,
                target,
                ..
            } if *target == prep_digest && stamp.sequence > latest_prep_seq => {
                Some((ApprovedBy::Human, target.clone()))
            }
            _ => None,
        })
}

/// Whether `evidence` currently owes a human irreversibility sign-off under
/// effective `workflow.irreversible_sign_off == setting_on`.
pub fn irreversibility_sign_off_owed(evidence: &TodoEvidence, setting_on: bool) -> bool {
    setting_on
        && evidence.kind != TodoKind::Task
        && crate::evidence::latest_irreversibility(&evidence.stamps)
            .is_some_and(|(_, flag, _)| flag)
        && current_irreversibility_sign_off(evidence).is_none()
}

/// Whether an active todo is currently stopped at a blocked boundary waiting
/// for a human irreversibility sign-off (`workflow` Invariant 3).
pub fn waiting_for_irreversibility_sign_off(evidence: &TodoEvidence, setting_on: bool) -> bool {
    if evidence.status != TodoStatus::Active || !irreversibility_sign_off_owed(evidence, setting_on)
    {
        return false;
    }
    crate::evidence::in_active_build(&evidence.stamps, &evidence.artifacts)
        || crate::evidence::current_irreversibility_wait(&evidence.stamps, &evidence.artifacts)
}

/// Pure derivation of the lifecycle phase (`prep` or `work`) a todo's current
/// recorded evidence places it in (`workflow` domain, `work-dispatch`).
pub fn dispatch_phase(evidence: &TodoEvidence) -> AutostartPhase {
    if evidence.kind == TodoKind::Task {
        return if task_approval_satisfied(evidence) {
            AutostartPhase::Work
        } else {
            AutostartPhase::Prep
        };
    }
    if crate::evidence::work_gate_released(&evidence.stamps, &evidence.artifacts)
        || crate::evidence::in_active_build(&evidence.stamps, &evidence.artifacts)
        || (crate::evidence::current_irreversibility_wait(&evidence.stamps, &evidence.artifacts)
            && prd_approval_satisfied(evidence))
    {
        AutostartPhase::Work
    } else {
        AutostartPhase::Prep
    }
}

/// Whether current evidence still needs a human's approval (for board
/// `Needs you` reflection and suppressing premature runner re-dispatch).
pub fn waiting_for_human_approval(evidence: &TodoEvidence, irreversible_sign_off: bool) -> bool {
    if evidence.status != TodoStatus::Active {
        return false;
    }
    let ledger = Ledger::new(evidence);
    let needs = |gate, artifact, revoked| {
        ledger.current(artifact).is_some_and(|digest| {
            current_approval(&ledger, gate, artifact, revoked).map(|(_, target)| target)
                != Some(digest)
        })
    };
    let awaiting_pr_owner = evidence.owner_gate.as_ref().is_some_and(|gate| {
        if !gate.owner_gated || current_finalize_ready(evidence).is_some() {
            return false;
        }
        let empty_writers = BTreeSet::new();
        let current_approved_build = evidence
            .stamps
            .iter()
            .rev()
            .find_map(|s| match &s.fact {
                StampFact::BuildVerdict {
                    verdict,
                    target,
                    report,
                } => Some(Some((s, *verdict, target, report))),
                StampFact::BuildComplete { .. } | StampFact::Kickback { .. } => Some(None),
                _ => None,
            })
            .flatten()
            .filter(|(stamp, verdict, _, report)| {
                *verdict == BuildVerdict::Approve
                    && ledger.current(artifact_names::REVIEW_FINDINGS) == Some(*report)
                    && is_independent_reviewer(evidence, &stamp.actor, &empty_writers)
            });
        let Some((_, _, target, _)) = current_approved_build else {
            return false;
        };
        if gate.approved_heads.contains(target) {
            return false;
        }
        let disposition_fresh = evidence
            .stamps
            .iter()
            .rev()
            .find_map(|s| match &s.fact {
                StampFact::VerificationDisposition { .. } => Some(true),
                StampFact::BuildComplete { .. } | StampFact::Kickback { .. } => Some(false),
                _ => None,
            })
            .unwrap_or(false);
        disposition_fresh && handoff_disposition(evidence, target, &empty_writers).is_ok()
    });
    prd_waiting_for_human_approval(evidence).is_some()
        || (evidence.kind == TodoKind::Task
            && needs(ApprovalGate::Task, artifact_names::TASK_PLAN, None))
        || awaiting_pr_owner
        || waiting_for_irreversibility_sign_off(evidence, irreversible_sign_off)
}

/// The current build verdict if any (ignoring superseded verdicts).
pub(crate) fn current_build_verdict(
    evidence: &TodoEvidence,
) -> Option<(BuildVerdict, &CommitSha, &ContentDigest)> {
    evidence.stamps.iter().rev().find_map(|s| match &s.fact {
        StampFact::BuildVerdict {
            verdict,
            target,
            report,
        } => Some((*verdict, target, report)),
        _ => None,
    })
}

/// The latest verification disposition recorded for the todo, with the
/// commit and report it binds: the only one that can be current
/// (`artifact-currency`, "Verification-disposition currency").
fn latest_disposition(
    evidence: &TodoEvidence,
) -> Option<(
    &StampRecord,
    VerificationDisposition,
    &CommitSha,
    &ContentDigest,
)> {
    evidence.stamps.iter().rev().find_map(|s| match &s.fact {
        StampFact::VerificationDisposition {
            disposition,
            commit,
            report,
            ..
        } => Some((s, *disposition, commit, report)),
        _ => None,
    })
}

/// The handoff half of invariant 2 (`delivery-cycle`, "Live verification
/// disposition"): the latest verification disposition names `candidate`,
/// binds the current `verification-findings` report and admits handoff,
/// and a pass was recorded by a session independent of the claim holder,
/// driver and writers. One predicate for
/// `--finalize-ready` and the ledger, so the ledger never advertises a
/// readiness that refuses. The error names what is owed.
pub(crate) fn handoff_disposition(
    evidence: &TodoEvidence,
    candidate: &CommitSha,
    commit_writers: &BTreeSet<String>,
) -> Result<(), String> {
    // Ledger reasons are joined with `; `, so none holds one.
    const OWED: &str = "a pass, tier_0_skip or hotfix_deferred is owed at this commit";
    let Some((stamp, disposition, commit, report)) = latest_disposition(evidence) else {
        return Err(format!("no verification disposition recorded ({OWED})"));
    };
    if commit != candidate {
        return Err(format!(
            "latest verification disposition, {disposition}, names another commit ({OWED})"
        ));
    }
    let current_report = evidence
        .artifacts
        .iter()
        .find(|a| a.name.as_str() == artifact_names::VERIFICATION_FINDINGS)
        .and_then(|a| a.versions.last())
        .map(|v| &v.digest);
    if current_report != Some(report) {
        return Err(format!(
            "verification-findings changed since the latest disposition, {disposition}, was recorded (one is owed for the current report)"
        ));
    }
    if !disposition.admits_handoff() {
        return Err(format!(
            "latest verification disposition is {disposition} ({OWED})"
        ));
    }
    if disposition == VerificationDisposition::Pass
        && !is_independent_reviewer(evidence, &stamp.actor, commit_writers)
    {
        return Err("the verification pass requires an independent session".to_owned());
    }
    Ok(())
}

/// The latest finalize-ready commit if it still stands (no later build
/// completion, kickback, or `changes_requested` build-review revision).
pub(crate) fn current_finalize_ready(evidence: &TodoEvidence) -> Option<&CommitSha> {
    evidence
        .stamps
        .iter()
        .rev()
        .find_map(|s| match &s.fact {
            StampFact::FinalizeReady { commit } => Some(Some(commit)),
            StampFact::BuildComplete { .. }
            | StampFact::Kickback { .. }
            | StampFact::BuildVerdict {
                verdict: BuildVerdict::ChangesRequested,
                ..
            } => Some(None),
            _ => None,
        })
        .flatten()
}

/// Whether a finalize handoff is already pending for the current published
/// head (so the runner should wait for `integrate` rather than re-dispatching
/// `todo-owner`).
pub(crate) fn finalize_handoff_pending(evidence: &TodoEvidence, observed: &Observations) -> bool {
    let Some(finalized) = current_finalize_ready(evidence) else {
        return false;
    };
    if !prd_approval_satisfied(evidence) {
        return false;
    }
    let head = observed
        .branch_head
        .as_ref()
        .or_else(|| observed.worktree.as_ref().and_then(|w| w.head.as_ref()))
        .or(observed.remote_head.as_ref());
    head == Some(finalized)
}

/// Factual progress fingerprint for runner stall detection (`executions.rs`).
/// Changes whenever a stamp, artifact version, attempt state, or git head
/// advances.
pub(crate) fn progress_fingerprint(evidence: &TodoEvidence, observed: &Observations) -> String {
    let max_seq = evidence
        .stamps
        .iter()
        .map(|s| s.sequence)
        .chain(
            evidence
                .artifacts
                .iter()
                .flat_map(|a| a.versions.iter().map(|v| v.sequence)),
        )
        .max()
        .unwrap_or(0);
    let head = observed
        .worktree
        .as_ref()
        .and_then(|w| w.head.as_ref())
        .or(observed.branch_head.as_ref())
        .map(|h| &h.as_str()[..8.min(h.as_str().len())])
        .unwrap_or("none");
    let active_attempts = evidence
        .bindings
        .iter()
        .filter(|b| open_role_attempt(b))
        .map(|b| {
            format!(
                "{}:{}:{}",
                b.role,
                b.attempt.number,
                if live_role_attempt(b) {
                    "live"
                } else {
                    "nostart"
                }
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let pushed = observed.branch_head.is_some() && observed.branch_head == observed.remote_head;
    format!(
        "s{max_seq}:b{}:h{head}:p{}:a[{active_attempts}]",
        evidence
            .bindings
            .iter()
            .filter(|b| b.session.is_some())
            .count(),
        u8::from(pushed)
    )
}

/// A role attempt open on the todo: an unreleased workspace or child
/// attempt. A driver or task binding is not one.
fn open_role_attempt(binding: &RoleBinding) -> bool {
    matches!(
        binding.attempt.assignment,
        AssignmentKind::Workspace | AssignmentKind::Child
    ) && binding.attempt.released_at.is_none()
}

/// An open role attempt that was not declared not started.
pub(crate) fn live_role_attempt(binding: &RoleBinding) -> bool {
    open_role_attempt(binding) && binding.attempt.no_start_reason.is_none()
}

/// Drift classification of one tracked artifact from current grounding and
/// drift-review stamps.
fn drift_status(
    ledger: &Ledger<'_>,
    artifact: &str,
    observed: &Observations,
) -> Option<DriftStatus> {
    let version = ledger.current_version(artifact)?;
    let grounding_drifted = observed
        .grounding
        .get(artifact)
        .is_some_and(|g| g.drifted());
    let upstream_drifted = upstream_of(artifact).iter().any(|u| {
        let recorded = version
            .derived_from
            .iter()
            .find(|up| up.artifact.as_str() == *u)
            .and_then(|up| up.digest.as_ref());
        let current = ledger.current(u);
        recorded != current && current.is_some()
    });
    if !grounding_drifted && !upstream_drifted {
        return Some(DriftStatus::Fresh);
    }
    let latest_review = ledger
        .evidence
        .stamps
        .iter()
        .rev()
        .find_map(|s| match &s.fact {
            StampFact::DriftReviewed {
                artifact: reviewed,
                class,
                examined,
                ..
            } if reviewed.as_str() == artifact => Some((s.sequence, *class, examined)),
            _ => None,
        });
    let Some((seq, class, examined)) = latest_review else {
        return Some(DriftStatus::Pending);
    };
    if examined != &version.digest || seq < version.sequence {
        return Some(DriftStatus::Pending);
    }
    if class == DriftClass::Cosmetic
        && observed
            .judged_grounding
            .get(artifact)
            .is_some_and(|g| g.changed())
    {
        return Some(DriftStatus::Pending);
    }
    Some(match class {
        DriftClass::Cosmetic => DriftStatus::Cosmetic,
        DriftClass::Substantive => DriftStatus::Substantive,
    })
}

/// Pure factual derivation of [`TodoLedger`].
pub(crate) fn derive_ledger(
    evidence: &TodoEvidence,
    observed: &Observations,
    prerequisites: Vec<(TodoSlug, PrerequisiteStanding)>,
    irreversible_sign_off: bool,
) -> TodoLedger {
    let ledger = Ledger::new(evidence);
    let branch = evidence
        .branch
        .clone()
        .or_else(|| selected_workspace(evidence).and_then(|b| b.attempt.branch.clone()));
    let pushed = observed.branch_head.is_some()
        && observed.remote_head.is_some()
        && observed.branch_head == observed.remote_head;

    let workspace = WorkspaceFact {
        branch,
        worktree_path: observed.worktree_path.clone(),
        worktree_exists: observed.worktree.is_some(),
        worktree_clean: observed.worktree.as_ref().map(|w| w.clean),
        worktree_head: observed.worktree.as_ref().and_then(|w| w.head.clone()),
        branch_head: observed.branch_head.clone(),
        remote_head: observed.remote_head.clone(),
        pushed,
    };

    let active_attempts: Vec<AttemptFact> = evidence
        .bindings
        .iter()
        .filter(|b| b.attempt.released_at.is_none())
        .map(|b| AttemptFact {
            role: b.role.clone(),
            attempt: b.attempt.number,
            assignment: b.attempt.assignment,
            session: b.session.clone(),
            base_head: b.attempt.base_head.clone(),
            completed_head: b.attempt.completed_head.clone(),
            failure_reason: b.attempt.failure_reason.clone(),
            active: true,
        })
        .collect();

    let artifacts: Vec<ArtifactFact> = evidence
        .artifacts
        .iter()
        .filter_map(|a| {
            let last = a.versions.last()?;
            let drift = DRIFT_ARTIFACTS
                .contains(&a.name.as_str())
                .then(|| drift_status(&ledger, a.name.as_str(), observed))
                .flatten();
            Some(ArtifactFact {
                name: a.name.as_str().to_owned(),
                versions: a.versions.len(),
                current_digest: last.digest.clone(),
                drift,
            })
        })
        .collect();

    let mut preparation_reviews = Vec::new();
    for (phase, phase_name, target_art, report_art) in [
        (
            PreparationReview::PrdReview,
            "prd_review",
            artifact_names::PRD,
            artifact_names::PRD_REVIEW_FINDINGS,
        ),
        (
            PreparationReview::ArchitectureReview,
            "architecture_review",
            artifact_names::ARCHITECTURE,
            artifact_names::ARCHITECTURE_REVIEW_FINDINGS,
        ),
        (
            PreparationReview::PlanReview,
            "plan_review",
            artifact_names::IMPLEMENTATION_PLAN,
            artifact_names::PLAN_REVIEW_FINDINGS,
        ),
    ] {
        let invalidated = ledger.latest_invalidation(phase);
        let invalidated_seq = crate::evidence::latest_invalidation_seq(&evidence.stamps, phase);
        let start = invalidated.map_or(0, |i| i + 1);
        if let Some((stamp, verdict, target, report)) = evidence.stamps[start..]
            .iter()
            .rev()
            .find_map(|s| match &s.fact {
                StampFact::PreparationVerdict {
                    phase: p,
                    verdict,
                    target,
                    report,
                } if *p == phase => Some((s, *verdict, target.clone(), report.clone())),
                _ => None,
            })
        {
            let current = if phase == PreparationReview::PrdReview {
                let prd_current = ledger.current_version(target_art).is_some_and(|v| {
                    v.digest == target
                        && v.sequence < stamp.sequence
                        && invalidated_seq.is_none_or(|inv| v.sequence > inv)
                });
                let findings_current = ledger
                    .current_version(report_art)
                    .is_some_and(|v| v.digest == report && v.sequence < stamp.sequence);
                prd_current
                    && findings_current
                    && is_independent_prd_reviewer(evidence, &stamp.actor)
            } else {
                ledger.current(target_art) == Some(&target)
                    && ledger.current(report_art) == Some(&report)
            };
            preparation_reviews.push(ReviewFact {
                phase: phase_name.to_owned(),
                verdict,
                target_digest: target,
                report_digest: report,
                current,
                open_findings: verdict == ReviewVerdict::NeedsWork && current,
            });
        }
    }

    let build_review = evidence.stamps.iter().rev().find_map(|s| match &s.fact {
        StampFact::BuildVerdict {
            verdict,
            target,
            report,
        } => {
            let report_matches = ledger.current(artifact_names::REVIEW_FINDINGS) == Some(report);
            let head = observed
                .worktree
                .as_ref()
                .and_then(|w| w.head.as_ref())
                .or(observed.branch_head.as_ref());
            let binding = if !report_matches {
                BuildReviewBinding::ReportChanged
            } else if head == Some(target) {
                BuildReviewBinding::ExactTarget
            } else {
                head.map_or(BuildReviewBinding::Unbound, |_| {
                    BuildReviewBinding::TodoChanged
                })
            };
            let independent = is_independent_reviewer(evidence, &s.actor, &observed.commit_writers);
            Some(BuildReviewFact {
                verdict: *verdict,
                target_commit: target.clone(),
                report_digest: report.clone(),
                reviewer: actor_word(&s.actor),
                independent,
                binding,
                open_findings: *verdict == BuildVerdict::ChangesRequested
                    && binding == BuildReviewBinding::ExactTarget,
            })
        }
        _ => None,
    });

    let deferrals_open = ledger.current(artifact_names::DEFERRALS).is_some_and(|d| {
        !evidence.stamps.iter().rev().any(
            |s| matches!(&s.fact, StampFact::DeferralsProcessed { deferrals } if deferrals == d),
        )
    });

    let finalize_ready_commit = current_finalize_ready(evidence).cloned();

    let observed_head = observed
        .worktree
        .as_ref()
        .and_then(|w| w.head.as_ref())
        .or(observed.branch_head.as_ref());
    let verification = latest_disposition(evidence).map(|(s, disposition, commit, report)| {
        let follow_up = match &s.fact {
            StampFact::VerificationDisposition { follow_up, .. } => follow_up.clone(),
            _ => None,
        };
        let binding = if observed_head != Some(commit) {
            VerificationBinding::StaleCommit
        } else if ledger.current(artifact_names::VERIFICATION_FINDINGS) != Some(report) {
            VerificationBinding::StaleReport
        } else {
            VerificationBinding::Current
        };
        VerificationFact {
            disposition,
            commit: commit.clone(),
            report_digest: report.clone(),
            recorder: actor_word(&s.actor),
            role: s.role.clone(),
            follow_up,
            binding,
            admits_handoff: observed_head.is_some_and(|head| {
                handoff_disposition(evidence, head, &observed.commit_writers).is_ok()
            }),
        }
    });
    // Gate 1: Interference lock
    let active_workspace_attempt = evidence
        .bindings
        .iter()
        .rev()
        .find(|b| {
            matches!(
                b.attempt.assignment,
                AssignmentKind::Workspace | AssignmentKind::Child
            ) && b.attempt.released_at.is_none()
        })
        .map(|b| format!("{}/{}", b.role, b.attempt.number));

    // Gate 3: Human-owned approvals
    let prd_approval = {
        let requires_prd =
            evidence.kind == TodoKind::Feature || ledger.current(artifact_names::PRD).is_some();
        if !requires_prd {
            ApprovalStatus::NotRequired
        } else if let Some((by, target)) = current_prd_approval(evidence) {
            ApprovalStatus::Approved {
                by,
                target_digest: target.clone(),
            }
        } else {
            ApprovalStatus::Pending {
                approver: "human".to_owned(),
                target_digest: ledger.current(artifact_names::PRD).cloned(),
            }
        }
    };

    let task_approval = if evidence.kind != TodoKind::Task {
        ApprovalStatus::NotRequired
    } else {
        match (
            ledger.current(artifact_names::TASK_PLAN),
            current_approval(&ledger, ApprovalGate::Task, artifact_names::TASK_PLAN, None),
        ) {
            (Some(digest), Some((by, target))) if target == digest => ApprovalStatus::Approved {
                by,
                target_digest: target.clone(),
            },
            (digest, _) => ApprovalStatus::Pending {
                approver: "human".to_owned(),
                target_digest: digest.cloned(),
            },
        }
    };

    let irreversibility =
        crate::evidence::latest_irreversibility(&evidence.stamps).map(|(stamp, flag, reason)| {
            IrreversibilityFact {
                irreversible: flag,
                reason: reason.to_owned(),
                by: actor_word(&stamp.actor),
                sequence: stamp.sequence,
            }
        });

    let irreversibility_sign_off = if !irreversible_sign_off
        || evidence.kind == TodoKind::Task
        || !irreversibility
            .as_ref()
            .is_some_and(|fact| fact.irreversible)
    {
        ApprovalStatus::NotRequired
    } else if let Some((by, target_digest)) = current_irreversibility_sign_off(evidence) {
        ApprovalStatus::Approved { by, target_digest }
    } else {
        ApprovalStatus::Pending {
            approver: "human".to_owned(),
            target_digest: crate::evidence::preparation_digest(&evidence.artifacts),
        }
    };

    // Gate 2: Independent exact-SHA handoff gate for integrate
    let integrate_review_gate = {
        let mut reasons = Vec::new();
        if active_workspace_attempt.is_some() {
            reasons.push("active workspace attempt must be released".to_owned());
        }
        if matches!(prd_approval, ApprovalStatus::Pending { .. }) {
            reasons.push("PRD approval required".to_owned());
        }
        if matches!(irreversibility_sign_off, ApprovalStatus::Pending { .. }) {
            reasons.push("irreversibility sign-off required".to_owned());
        }
        match &observed.worktree {
            // The handoff found it settled, here or on the computer it is on.
            None if finalize_ready_commit.is_some()
                && finalize_ready_commit == observed.branch_head => {}
            None => reasons.push("worktree not present".to_owned()),
            Some(wt) if !wt.clean => reasons.push("worktree has uncommitted changes".to_owned()),
            _ => {}
        }
        let head = observed
            .worktree
            .as_ref()
            .and_then(|w| w.head.clone())
            .or_else(|| observed.branch_head.clone());
        if !pushed || head != observed.branch_head {
            reasons.push("workspace, local and published heads differ".to_owned());
        }
        match &build_review {
            Some(br)
                if br.verdict == BuildVerdict::Approve
                    && br.independent
                    && br.binding == BuildReviewBinding::ExactTarget => {}
            Some(br) if !br.independent => {
                reasons.push("build review approve is not independent".to_owned());
            }
            Some(br) if br.verdict != BuildVerdict::Approve => {
                reasons.push("build review has changes_requested".to_owned());
            }
            Some(_) => {
                reasons.push(
                    "build review approve does not match exact current HEAD and findings"
                        .to_owned(),
                );
            }
            None => {
                reasons.push("no independent build_review approve stamp".to_owned());
            }
        }
        if let Some(head) = &head
            && let Err(why) = handoff_disposition(evidence, head, &observed.commit_writers)
        {
            reasons.push(why);
        }
        if reasons.is_empty()
            && let Some(commit) = head
        {
            IntegrateGateStatus::Ready {
                finalize_stamped: finalize_ready_commit.as_ref() == Some(&commit),
                commit,
            }
        } else {
            IntegrateGateStatus::Blocked { reasons }
        }
    };

    let prerequisites_satisfied = prerequisites
        .iter()
        .all(|(_, s)| *s == PrerequisiteStanding::Delivered);
    let prerequisites = prerequisites
        .into_iter()
        .map(|(slug, standing)| PrerequisiteFact { slug, standing })
        .collect();

    TodoLedger {
        project: evidence.project.clone(),
        slug: evidence.slug.clone(),
        kind: evidence.kind,
        status: evidence.status,
        claimed: evidence.claim.is_some(),
        claim_session: evidence.claim.as_ref().and_then(|c| c.session.clone()),
        hold_reason: evidence.hold.as_ref().map(|h| h.reason.clone()),
        hold_needs_human: evidence.hold.as_ref().map(|h| h.needs_human),
        delivery_commit: evidence.delivery.clone(),
        irreversibility,
        workspace,
        active_attempts,
        artifacts,
        preparation_reviews,
        build_review,
        deferrals_open,
        verification,
        finalize_ready_commit,
        prerequisites,
        prerequisites_satisfied,
        gates: GatesFact {
            active_workspace_attempt,
            prd_approval,
            task_approval,
            irreversibility_sign_off,
            integrate_review_gate,
        },
    }
}

/// Who acted, in the ledger's words.
fn actor_word(actor: &Actor) -> String {
    match actor {
        Actor::Session(id) => id.to_string(),
        Actor::GitHub { login } => format!("@{login}"),
        Actor::Person { name } => name.clone(),
    }
}

/// Whether any prerequisite artifact snapshot in `dependencies` changed or
/// no longer resolves against `prerequisites`.
pub(crate) fn dependency_change(
    dependencies: &[DependencyDigest],
    prerequisites: &[TodoEvidence],
) -> (bool, bool) {
    let mut changed = false;
    let mut unresolved = false;
    for dep in dependencies {
        let Some(id) = &dep.id else {
            unresolved = true;
            continue;
        };
        let Some(other) = prerequisites.iter().find(|e| &e.id == id) else {
            unresolved = true;
            continue;
        };
        let current = other
            .artifacts
            .iter()
            .find(|a| a.name == dep.artifact)
            .and_then(|a| a.versions.last())
            .map(|v| &v.digest);
        if current != dep.digest.as_ref() {
            changed = true;
        }
    }
    (changed, unresolved)
}

/// Standing of every prerequisite in `evidence.prerequisites`.
pub(crate) fn standings<E>(
    prerequisites: &[Prerequisite],
    mut load: impl FnMut(&TodoSlug) -> Result<Option<TodoEvidence>, E>,
) -> Result<Vec<(TodoSlug, PrerequisiteStanding)>, E> {
    let mut out = Vec::with_capacity(prerequisites.len());
    let mut seen_slugs = BTreeSet::new();
    let mut seen_holders = BTreeSet::new();
    for prereq in prerequisites {
        match prereq {
            Prerequisite::EmptyHolder(slug) => {
                if seen_slugs.insert(slug.clone()) {
                    out.push((slug.clone(), PrerequisiteStanding::EmptyHolder));
                }
            }
            Prerequisite::DeliveredHolder { id, slug } => {
                // Satisfied on durable identity without re-resolving the slug,
                // and deduplicated separately from slug-addressed prerequisites
                // so a satisfied holder cannot mask a newer same-name live todo.
                if seen_holders.insert(id.clone()) {
                    out.push((slug.clone(), PrerequisiteStanding::Delivered));
                }
            }
            Prerequisite::Todo(slug) => {
                if !seen_slugs.insert(slug.clone()) {
                    continue;
                }
                let standing = match load(slug)? {
                    None => PrerequisiteStanding::NotFound,
                    Some(other) if other.status == TodoStatus::Delivered => {
                        PrerequisiteStanding::Delivered
                    }
                    Some(_) => PrerequisiteStanding::Undelivered,
                };
                out.push((slug.clone(), standing));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::_testing::{digest, session, sha, todo};
    use super::*;

    /// A claimed change with a `verification-findings` report `report`.
    fn verified(report: &str) -> TodoEvidence {
        todo(TodoKind::Change)
            .artifact(artifact_names::VERIFICATION_FINDINGS, report)
            .claimed()
            .build()
    }

    /// `disposition` of `commit` against report `report`, by `who`.
    fn disposed(
        evidence: &mut TodoEvidence,
        who: &str,
        disposition: VerificationDisposition,
        commit: &CommitSha,
        report: &str,
    ) {
        let sequence = evidence.stamps.len() as u64 + 100;
        evidence.stamps.push(StampRecord {
            source_comment_key: None,
            fact: StampFact::VerificationDisposition {
                disposition,
                commit: commit.clone(),
                report: digest(report),
                follow_up: None,
            },
            at: jiff::Timestamp::from_second(1_800_000_100).unwrap(),
            actor: Actor::Session(session(who)),
            model: None,
            eval_fingerprint: None,
            role: None,
            human_involved: None,
            sequence,
            model_provenance: Default::default(),
        });
    }

    #[test]
    fn a_disposition_admits_handoff_only_at_its_commit_and_report() {
        let head = sha('a');
        let mut evidence = verified("tier 0");
        assert!(handoff_disposition(&evidence, &head, &BTreeSet::new()).is_err());
        disposed(
            &mut evidence,
            "orchestrator",
            VerificationDisposition::Tier0Skip,
            &head,
            "tier 0",
        );
        assert_eq!(
            handoff_disposition(&evidence, &head, &BTreeSet::new()),
            Ok(())
        );
        // A new candidate commit carries none until one is recorded for it.
        assert!(handoff_disposition(&evidence, &sha('b'), &BTreeSet::new()).is_err());
        // A rewritten report leaves the disposition as history.
        let mut rewritten = evidence.clone();
        rewritten.artifacts[0].versions[0].digest = digest("tier 0, revised");
        assert!(handoff_disposition(&rewritten, &head, &BTreeSet::new()).is_err());
    }

    #[test]
    fn only_the_latest_disposition_counts() {
        let head = sha('a');
        let mut evidence = verified("live run");
        disposed(
            &mut evidence,
            "orchestrator",
            VerificationDisposition::Tier0Skip,
            &head,
            "live run",
        );
        disposed(
            &mut evidence,
            "verifier",
            VerificationDisposition::Fail,
            &head,
            "live run",
        );
        assert!(handoff_disposition(&evidence, &head, &BTreeSet::new()).is_err());
        disposed(
            &mut evidence,
            "verifier",
            VerificationDisposition::Pass,
            &head,
            "live run",
        );
        assert_eq!(
            handoff_disposition(&evidence, &head, &BTreeSet::new()),
            Ok(())
        );
    }

    #[test]
    fn a_pass_admits_only_when_its_recorder_is_independent() {
        let head = sha('a');
        let mut evidence = verified("live run");
        disposed(
            &mut evidence,
            "orchestrator",
            VerificationDisposition::Pass,
            &head,
            "live run",
        );
        assert!(handoff_disposition(&evidence, &head, &BTreeSet::new()).is_err());
        let mut independent = verified("live run");
        disposed(
            &mut independent,
            "verifier",
            VerificationDisposition::Pass,
            &head,
            "live run",
        );
        assert_eq!(
            handoff_disposition(&independent, &head, &BTreeSet::new()),
            Ok(())
        );
        assert!(
            handoff_disposition(
                &independent,
                &head,
                &BTreeSet::from([session("verifier").to_string()])
            )
            .is_err()
        );
    }

    /// A bug whose commit `head` an independent reviewer approved, and its
    /// settled, published checkout.
    fn approved_at(head: &CommitSha) -> (TodoEvidence, Observations) {
        let mut evidence = todo(TodoKind::Bug)
            .artifact(artifact_names::INPUT, "fix crash")
            .artifact(artifact_names::REVIEW_FINDINGS, "looks great")
            .artifact(artifact_names::VERIFICATION_FINDINGS, "tier 0")
            .claimed()
            .build();
        // Independent reviewer stamps approve on exact HEAD
        evidence.stamps.push(crate::evidence::StampRecord {
            source_comment_key: None,
            fact: StampFact::BuildVerdict {
                verdict: BuildVerdict::Approve,
                target: head.clone(),
                report: digest("looks great"),
            },
            at: jiff::Timestamp::from_second(1_800_000_010).unwrap(),
            actor: Actor::Session(session("independent-reviewer")),
            model: None,
            eval_fingerprint: None,
            role: Some(RoleName::parse("build-reviewer").unwrap()),
            human_involved: None,
            sequence: 10,
            model_provenance: Default::default(),
        });
        let observed = Observations {
            worktree: Some(WorktreeObservation {
                clean: true,
                head: Some(head.clone()),
            }),
            worktree_path: Some(PathBuf::from("/tmp/wt")),
            branch_head: Some(head.clone()),
            remote_head: Some(head.clone()),
            ..Default::default()
        };
        (evidence, observed)
    }

    #[test]
    fn fast_track_bug_needs_no_prd_or_plan_to_pass_integrate_gate() {
        let head = sha('a');
        let (mut evidence, observed) = approved_at(&head);
        let ledger = derive_ledger(&evidence, &observed, Vec::new(), false);
        assert_eq!(ledger.gates.prd_approval, ApprovalStatus::NotRequired);
        // The handoff gate's second half: no disposition is current yet,
        // and that is the gate's one reason.
        assert!(matches!(
            &ledger.gates.integrate_review_gate,
            IntegrateGateStatus::Blocked { reasons } if reasons.len() == 1
        ));
        disposed(
            &mut evidence,
            "orchestrator",
            VerificationDisposition::Tier0Skip,
            &head,
            "tier 0",
        );
        let ledger = derive_ledger(&evidence, &observed, Vec::new(), false);
        assert_eq!(
            ledger.gates.integrate_review_gate,
            IntegrateGateStatus::Ready {
                commit: head,
                finalize_stamped: false,
            }
        );
        assert_eq!(
            ledger.verification.map(|v| (v.binding, v.admits_handoff)),
            Some((VerificationBinding::Current, true))
        );
    }

    #[test]
    fn a_handoff_stands_while_its_checkout_is_on_another_computer() {
        let head = sha('a');
        let (mut evidence, mut observed) = approved_at(&head);
        disposed(
            &mut evidence,
            "orchestrator",
            VerificationDisposition::Tier0Skip,
            &head,
            "tier 0",
        );
        observed.worktree = None;
        let gate = |evidence: &TodoEvidence| {
            derive_ledger(evidence, &observed, Vec::new(), false)
                .gates
                .integrate_review_gate
        };
        assert!(matches!(
            gate(&evidence),
            IntegrateGateStatus::Blocked { .. }
        ));

        let commit = head.clone();
        evidence
            .stamps
            .push(phase_stamp(StampFact::FinalizeReady { commit }, 13));

        assert_eq!(
            gate(&evidence),
            IntegrateGateStatus::Ready {
                commit: head,
                finalize_stamped: true,
            }
        );
    }

    #[test]
    fn self_approval_by_the_claim_holder_fails_integrate_gate() {
        let head = sha('b');
        let mut evidence = todo(TodoKind::Bug)
            .artifact(artifact_names::INPUT, "fix crash")
            .artifact(artifact_names::REVIEW_FINDINGS, "self approved")
            .claimed()
            .build();
        evidence.stamps.push(crate::evidence::StampRecord {
            source_comment_key: None,
            fact: StampFact::BuildVerdict {
                verdict: BuildVerdict::Approve,
                target: head.clone(),
                report: digest("self approved"),
            },
            at: jiff::Timestamp::from_second(1_800_000_010).unwrap(),
            // Same session as claim holder ("orchestrator")!
            actor: Actor::Session(session("orchestrator")),
            model: None,
            eval_fingerprint: None,
            role: Some(RoleName::parse("build-reviewer").unwrap()),
            human_involved: None,
            sequence: 10,
            model_provenance: Default::default(),
        });
        let observed = Observations {
            worktree: Some(WorktreeObservation {
                clean: true,
                head: Some(head.clone()),
            }),
            worktree_path: Some(PathBuf::from("/tmp/wt")),
            branch_head: Some(head.clone()),
            remote_head: Some(head),
            ..Default::default()
        };
        let ledger = derive_ledger(&evidence, &observed, Vec::new(), false);
        assert!(matches!(
            ledger.gates.integrate_review_gate,
            IntegrateGateStatus::Blocked { .. }
        ));
    }

    #[test]
    fn feature_requires_prd_approval_before_integrate_gate() {
        let head = sha('c');
        let mut evidence = todo(TodoKind::Feature)
            .artifact(artifact_names::INPUT, "new feature")
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::REVIEW_FINDINGS, "looks good")
            .claimed()
            .build();
        evidence.stamps.push(crate::evidence::StampRecord {
            source_comment_key: None,
            fact: StampFact::BuildVerdict {
                verdict: BuildVerdict::Approve,
                target: head.clone(),
                report: digest("looks good"),
            },
            at: jiff::Timestamp::from_second(1_800_000_010).unwrap(),
            actor: Actor::Session(session("independent-reviewer")),
            model: None,
            eval_fingerprint: None,
            role: Some(RoleName::parse("build-reviewer").unwrap()),
            human_involved: None,
            sequence: 10,
            model_provenance: Default::default(),
        });
        let observed = Observations {
            worktree: Some(WorktreeObservation {
                clean: true,
                head: Some(head.clone()),
            }),
            worktree_path: Some(PathBuf::from("/tmp/wt")),
            branch_head: Some(head.clone()),
            remote_head: Some(head),
            ..Default::default()
        };
        let ledger = derive_ledger(&evidence, &observed, Vec::new(), false);
        assert!(matches!(
            ledger.gates.prd_approval,
            ApprovalStatus::Pending { .. }
        ));
        assert!(matches!(
            ledger.gates.integrate_review_gate,
            IntegrateGateStatus::Blocked { ref reasons }
                if reasons.iter().any(|r| r.contains("PRD approval"))
        ));
    }

    #[test]
    fn kickback_or_build_complete_resets_finalize_ready_at_same_head() {
        let head = sha('d');
        let observed = Observations {
            worktree: Some(WorktreeObservation {
                clean: true,
                head: Some(head.clone()),
            }),
            worktree_path: Some(PathBuf::from("/tmp/wt")),
            branch_head: Some(head.clone()),
            remote_head: Some(head.clone()),
            ..Default::default()
        };
        let stamp = |fact: StampFact, seq: u64| crate::evidence::StampRecord {
            source_comment_key: None,
            fact,
            at: jiff::Timestamp::from_second(1_800_000_000 + seq as i64).unwrap(),
            actor: Actor::Session(session("lead")),
            model: None,
            eval_fingerprint: None,
            role: Some(RoleName::parse("todo-owner").unwrap()),
            human_involved: None,
            sequence: seq,
            model_provenance: Default::default(),
        };

        let mut kicked = todo(TodoKind::Change).build();
        kicked.stamps.push(stamp(
            StampFact::FinalizeReady {
                commit: head.clone(),
            },
            1,
        ));
        assert_eq!(current_finalize_ready(&kicked), Some(&head));
        assert!(finalize_handoff_pending(&kicked, &observed));

        kicked.stamps.push(stamp(
            StampFact::Kickback {
                reason: "CI failed on main".into(),
                input: digest("input"),
                invalidated_plan: None,
                invalidated_reviews: Vec::new(),
            },
            2,
        ));
        assert_eq!(current_finalize_ready(&kicked), None);
        assert!(!finalize_handoff_pending(&kicked, &observed));

        let mut rebuilt = todo(TodoKind::Change).build();
        rebuilt.stamps.push(stamp(
            StampFact::FinalizeReady {
                commit: head.clone(),
            },
            1,
        ));
        rebuilt
            .stamps
            .push(stamp(StampFact::BuildComplete { head: head.clone() }, 2));
        assert_eq!(current_finalize_ready(&rebuilt), None);
        assert!(!finalize_handoff_pending(&rebuilt, &observed));

        let mut revised = todo(TodoKind::Change).build();
        revised.stamps.push(stamp(
            StampFact::FinalizeReady {
                commit: head.clone(),
            },
            1,
        ));
        revised.stamps.push(stamp(
            StampFact::BuildVerdict {
                verdict: BuildVerdict::ChangesRequested,
                target: head.clone(),
                report: digest("findings"),
            },
            2,
        ));
        assert_eq!(current_finalize_ready(&revised), None);
        assert!(!finalize_handoff_pending(&revised, &observed));
    }

    fn phase_stamp(fact: StampFact, seq: u64) -> crate::evidence::StampRecord {
        crate::evidence::StampRecord {
            source_comment_key: None,
            fact,
            at: jiff::Timestamp::from_second(1_800_000_000 + seq as i64).unwrap(),
            actor: Actor::Session(session("lead")),
            model: None,
            eval_fingerprint: None,
            role: Some(RoleName::parse("todo-owner").unwrap()),
            human_involved: None,
            sequence: seq,
            model_provenance: Default::default(),
        }
    }

    #[test]
    fn dispatch_phase_is_prep_for_new_repository_todo() {
        let evidence = todo(TodoKind::Change).build();
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Prep);
    }

    #[test]
    fn dispatch_phase_is_prep_for_feature_with_approved_prd_but_no_plan_review() {
        let mut evidence = todo(TodoKind::Feature)
            .artifact(artifact_names::PRD, "prd-v1")
            .build();
        evidence.stamps.push(phase_stamp(
            StampFact::Approval {
                gate: ApprovalGate::Prd,
                by: ApprovedBy::Human,
                target: digest("prd-v1"),
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            10,
        ));
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Prep);
    }

    #[test]
    fn dispatch_phase_stays_prep_on_plan_review_approve_without_build_entry() {
        let mut evidence = todo(TodoKind::Feature)
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::IMPLEMENTATION_PLAN, "plan-v1")
            .artifact(artifact_names::PLAN_REVIEW_FINDINGS, "findings-v1")
            .build();
        evidence.stamps.push(phase_stamp(
            StampFact::Approval {
                gate: ApprovalGate::Prd,
                by: ApprovedBy::Human,
                target: digest("prd-v1"),
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            10,
        ));
        evidence.stamps.push(phase_stamp(
            StampFact::PreparationVerdict {
                phase: PreparationReview::PlanReview,
                verdict: ReviewVerdict::Approve,
                target: digest("plan-v1"),
                report: digest("findings-v1"),
            },
            11,
        ));
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Prep);
    }

    #[test]
    fn dispatch_phase_returns_to_prep_after_kickback_following_build_started() {
        let mut evidence = todo(TodoKind::Change)
            .artifact(artifact_names::IMPLEMENTATION_PLAN, "plan-v1")
            .artifact(artifact_names::PLAN_REVIEW_FINDINGS, "findings-v1")
            .build();
        evidence.stamps.push(phase_stamp(
            StampFact::PreparationVerdict {
                phase: PreparationReview::PlanReview,
                verdict: ReviewVerdict::Approve,
                target: digest("plan-v1"),
                report: digest("findings-v1"),
            },
            10,
        ));
        evidence.stamps.push(phase_stamp(
            StampFact::BuildStarted {
                base: sha('a'),
                plan: Some(digest("plan-v1")),
            },
            11,
        ));
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Work);
        evidence.stamps.push(phase_stamp(
            StampFact::Kickback {
                reason: "replan".into(),
                input: digest("input"),
                invalidated_plan: Some(digest("plan-v1")),
                invalidated_reviews: crate::evidence::plan_review_only(),
            },
            12,
        ));
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Prep);
    }

    #[test]
    fn dispatch_phase_invalidates_work_gate_release_on_substantive_drift() {
        let mut evidence = todo(TodoKind::Change)
            .artifact(artifact_names::IMPLEMENTATION_PLAN, "plan-v1")
            .build();
        evidence.stamps.push(phase_stamp(
            StampFact::WorkGateHeld {
                plan: Some(digest("plan-v1")),
            },
            10,
        ));
        evidence.stamps.push(phase_stamp(
            StampFact::WorkGateReleased {
                plan: Some(digest("plan-v1")),
            },
            11,
        ));
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Work);
        evidence.stamps.push(phase_stamp(
            StampFact::DriftReviewed {
                artifact: crate::evidence::ArtifactName::new(artifact_names::ARCHITECTURE),
                class: DriftClass::Substantive,
                reason: "changed".into(),
                examined: digest("arch-v1"),
                grounding: Default::default(),
            },
            12,
        ));
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Prep);
    }

    #[test]
    fn dispatch_phase_is_work_for_fast_track_with_released_work_gate() {
        let mut evidence = todo(TodoKind::Bug)
            .artifact(artifact_names::INPUT, "fix-bug")
            .build();
        evidence
            .stamps
            .push(phase_stamp(StampFact::WorkGateHeld { plan: None }, 10));
        evidence
            .stamps
            .push(phase_stamp(StampFact::WorkGateReleased { plan: None }, 11));
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Work);
    }

    #[test]
    fn dispatch_phase_splits_task_before_and_after_task_approval() {
        let mut evidence = todo(TodoKind::Task)
            .artifact(artifact_names::TASK_PLAN, "task-plan-v1")
            .build();
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Prep);
        evidence.stamps.push(phase_stamp(
            StampFact::Approval {
                gate: ApprovalGate::Task,
                by: ApprovedBy::Human,
                target: digest("task-plan-v1"),
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            10,
        ));
        assert_eq!(dispatch_phase(&evidence), AutostartPhase::Work);
    }
    #[test]
    fn waiting_for_human_approval_reflects_owner_gated_pr_approval_state() {
        let head = sha('a');
        let review_stamp =
            |verdict, report: &str, actor: &str, seq: u64| crate::evidence::StampRecord {
                source_comment_key: None,
                fact: StampFact::BuildVerdict {
                    verdict,
                    target: head.clone(),
                    report: digest(report),
                },
                at: jiff::Timestamp::from_second(1_800_000_000 + seq as i64).unwrap(),
                actor: Actor::Session(session(actor)),
                model: None,
                eval_fingerprint: None,
                role: Some(RoleName::parse("build-reviewer").unwrap()),
                human_involved: None,
                sequence: seq,
                model_provenance: Default::default(),
            };
        let verify_stamp =
            |disposition, report: &str, actor: &str, seq: u64| crate::evidence::StampRecord {
                source_comment_key: None,
                fact: StampFact::VerificationDisposition {
                    disposition,
                    commit: head.clone(),
                    report: digest(report),
                    follow_up: None,
                },
                at: jiff::Timestamp::from_second(1_800_000_000 + seq as i64).unwrap(),
                actor: Actor::Session(session(actor)),
                model: None,
                eval_fingerprint: None,
                role: Some(RoleName::parse("verifier").unwrap()),
                human_involved: None,
                sequence: seq,
                model_provenance: Default::default(),
            };

        let mut evidence = todo(TodoKind::Bug)
            .claimed()
            .artifact(artifact_names::REVIEW_FINDINGS, "findings-v1")
            .artifact(artifact_names::VERIFICATION_FINDINGS, "verify-v1")
            .build();
        evidence.owner_gate = Some(crate::evidence::PullRequestOwnerGate {
            owner_gated: true,
            approved_heads: std::collections::BTreeSet::new(),
        });
        assert!(!waiting_for_human_approval(&evidence, false));

        // Build review approval alone (before verification) must NOT wait on owner.
        evidence.stamps.push(review_stamp(
            BuildVerdict::Approve,
            "findings-v1",
            "rev-1",
            1,
        ));
        assert!(!waiting_for_human_approval(&evidence, false));

        // Non-handoff verification disposition (Fail) must NOT wait on owner.
        evidence.stamps.push(verify_stamp(
            VerificationDisposition::Fail,
            "verify-v1",
            "ver-1",
            2,
        ));
        assert!(!waiting_for_human_approval(&evidence, false));

        // Self-verified Pass by claim holder ("orchestrator") must NOT wait on owner.
        evidence.stamps.push(verify_stamp(
            VerificationDisposition::Pass,
            "verify-v1",
            "orchestrator",
            3,
        ));
        assert!(!waiting_for_human_approval(&evidence, false));

        // Independent Pass on exact head with current findings -> waits on owner.
        evidence.stamps.push(verify_stamp(
            VerificationDisposition::Pass,
            "verify-v1",
            "ver-1",
            4,
        ));
        assert!(waiting_for_human_approval(&evidence, false));

        // Stale review-findings digest clears owner wait.
        let mut stale_review = evidence.clone();
        stale_review
            .artifacts
            .iter_mut()
            .find(|a| a.name.as_str() == artifact_names::REVIEW_FINDINGS)
            .unwrap()
            .versions
            .push(crate::evidence::ArtifactVersion {
                digest: digest("findings-v2"),
                writer: Actor::Session(session("rev-1")),
                created: jiff::Timestamp::from_second(1_800_000_050).unwrap(),
                derived_from: Vec::new(),
                sequence: 5,
                grounding: Default::default(),
            });
        assert!(!waiting_for_human_approval(&stale_review, false));

        // Later BuildComplete clears owner wait.
        let mut rebuilt = evidence.clone();
        rebuilt.stamps.push(phase_stamp(
            StampFact::BuildComplete { head: head.clone() },
            6,
        ));
        assert!(!waiting_for_human_approval(&rebuilt, false));

        // Already finalized todo must NOT show waiting on owner.
        let mut finalized = evidence.clone();
        finalized.stamps.push(phase_stamp(
            StampFact::FinalizeReady {
                commit: head.clone(),
            },
            6,
        ));
        assert!(!waiting_for_human_approval(&finalized, false));

        // Revised changes_requested clears owner wait.
        let mut revised = evidence.clone();
        revised.stamps.push(review_stamp(
            BuildVerdict::ChangesRequested,
            "findings-v1",
            "rev-1",
            6,
        ));
        assert!(!waiting_for_human_approval(&revised, false));

        // Owner approval on exact head clears owner wait.
        evidence
            .owner_gate
            .as_mut()
            .unwrap()
            .approved_heads
            .insert(head);
        assert!(!waiting_for_human_approval(&evidence, false));
    }

    fn irr_stamp(irreversible: bool, reason: &str, sequence: u64) -> StampRecord {
        phase_stamp(
            StampFact::Irreversibility {
                irreversible,
                reason: reason.to_owned(),
            },
            sequence,
        )
    }

    fn sign_off_stamp(target: ContentDigest, sequence: u64) -> StampRecord {
        phase_stamp(
            StampFact::Approval {
                gate: ApprovalGate::Irreversibility,
                by: ApprovedBy::Human,
                target,
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            sequence,
        )
    }

    #[test]
    fn irreversibility_sign_off_not_required_when_setting_off_unclassified_or_task() {
        let mut feat = todo(TodoKind::Feature)
            .artifact(artifact_names::INPUT, "intent")
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::IMPLEMENTATION_PLAN, "plan-v1")
            .artifact(artifact_names::PLAN_REVIEW_FINDINGS, "ok")
            .build();
        feat.stamps.push(irr_stamp(true, "drops column", 10));
        // Setting off -> NotRequired, never waits.
        let ledger_off = derive_ledger(&feat, &Observations::default(), Vec::new(), false);
        assert_eq!(
            ledger_off.gates.irreversibility_sign_off,
            ApprovalStatus::NotRequired
        );
        assert!(!waiting_for_irreversibility_sign_off(&feat, false));
        assert!(
            ledger_off
                .irreversibility
                .as_ref()
                .is_some_and(|i| i.irreversible)
        );

        // Setting on + unclassified -> NotRequired.
        let unclassified = todo(TodoKind::Change)
            .artifact(artifact_names::INPUT, "intent")
            .build();
        let ledger_unclassified =
            derive_ledger(&unclassified, &Observations::default(), Vec::new(), true);
        assert_eq!(
            ledger_unclassified.gates.irreversibility_sign_off,
            ApprovalStatus::NotRequired
        );
        assert!(!waiting_for_irreversibility_sign_off(&unclassified, true));

        // Setting on + task -> NotRequired even if stamped.
        let mut task = todo(TodoKind::Task)
            .artifact(artifact_names::INPUT, "intent")
            .artifact(artifact_names::TASK_PLAN, "task-v1")
            .build();
        task.stamps
            .push(irr_stamp(true, "external side effect", 10));
        let ledger_task = derive_ledger(&task, &Observations::default(), Vec::new(), true);
        assert_eq!(
            ledger_task.gates.irreversibility_sign_off,
            ApprovalStatus::NotRequired
        );
        assert!(!waiting_for_irreversibility_sign_off(&task, true));
    }

    #[test]
    fn irreversibility_wait_timing_avoids_mid_prep_deadlock_and_activates_at_plan_ready() {
        // Classified mid-prep feature/change/bug does not wait before reaching a blocked boundary.
        for (kind, extra) in [
            (TodoKind::Feature, Some((artifact_names::PRD, "prd-v1"))),
            (TodoKind::Change, None),
            (TodoKind::Bug, Some((artifact_names::DIAGNOSIS, "diag-v1"))),
        ] {
            let mut b = todo(kind).artifact(artifact_names::INPUT, "intent");
            if let Some((name, text)) = extra {
                b = b.artifact(name, text);
            }
            let mut ev = b.build();
            ev.stamps.push(irr_stamp(true, "one-way door", 10));
            assert!(irreversibility_sign_off_owed(&ev, true), "{kind:?}");
            assert!(!waiting_for_irreversibility_sign_off(&ev, true), "{kind:?}");
        }

        // Planned feature enters irreversibility wait via build-entry IrreversibilityWait,
        // not via optional plan_review alone.
        let mut planned = todo(TodoKind::Feature)
            .artifact(artifact_names::INPUT, "intent")
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::IMPLEMENTATION_PLAN, "plan-v1")
            .artifact(artifact_names::PLAN_REVIEW_FINDINGS, "ok")
            .build();
        planned.stamps.push(irr_stamp(true, "one-way door", 10));
        planned.stamps.push(phase_stamp(
            StampFact::Approval {
                gate: ApprovalGate::Prd,
                by: ApprovedBy::Human,
                target: digest("prd-v1"),
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            11,
        ));
        planned.stamps.push(phase_stamp(
            StampFact::PreparationVerdict {
                phase: PreparationReview::PlanReview,
                verdict: ReviewVerdict::Approve,
                target: digest("plan-v1"),
                report: digest("ok"),
            },
            12,
        ));
        assert!(!waiting_for_irreversibility_sign_off(&planned, true));
        let prep_digest = crate::evidence::preparation_digest(&planned.artifacts).unwrap();
        planned.stamps.push(phase_stamp(
            StampFact::IrreversibilityWait {
                target: prep_digest,
            },
            13,
        ));
        assert!(waiting_for_irreversibility_sign_off(&planned, true));
        assert!(waiting_for_human_approval(&planned, true));
    }

    #[test]
    fn fast_track_irreversibility_wait_enters_wait_and_clears_on_prep_revision() {
        let mut bug = todo(TodoKind::Bug)
            .artifact(artifact_names::INPUT, "bug v1")
            .build();
        bug.stamps.push(irr_stamp(true, "lossy repair", 10));
        let prep_v1 = crate::evidence::preparation_digest(&bug.artifacts).unwrap();
        bug.stamps.push(phase_stamp(
            StampFact::IrreversibilityWait { target: prep_v1 },
            11,
        ));
        assert!(waiting_for_irreversibility_sign_off(&bug, true));
        assert_eq!(dispatch_phase(&bug), AutostartPhase::Work);

        // Revising input clears the stale wait marker so prep can continue.
        bug.artifacts[0].versions.push(ArtifactVersion {
            digest: digest("bug v2"),
            writer: Actor::Person { name: "dev".into() },
            created: jiff::Timestamp::from_second(1_800_000_020).unwrap(),
            derived_from: Vec::new(),
            sequence: 12,
            grounding: crate::evidence::Grounding::default(),
        });
        assert!(!waiting_for_irreversibility_sign_off(&bug, true));
        assert_eq!(dispatch_phase(&bug), AutostartPhase::Prep);
    }

    #[test]
    fn continuing_owner_irreversibility_wait_drives_work_phase_and_invalidates_on_kickback() {
        let mut change = todo(TodoKind::Change)
            .artifact(artifact_names::INPUT, "change v1")
            .build();
        change
            .stamps
            .push(irr_stamp(true, "drops legacy table", 10));
        let prep_v1 = crate::evidence::preparation_digest(&change.artifacts).unwrap();
        change.stamps.push(phase_stamp(
            StampFact::IrreversibilityWait {
                target: prep_v1.clone(),
            },
            11,
        ));
        assert!(waiting_for_irreversibility_sign_off(&change, true));
        assert_eq!(dispatch_phase(&change), AutostartPhase::Work);

        // Human sign-off clears the wait while keeping work phase ready for pickup.
        change.stamps.push(phase_stamp(
            StampFact::Approval {
                gate: ApprovalGate::Irreversibility,
                by: ApprovedBy::Human,
                target: prep_v1,
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            12,
        ));
        assert!(!waiting_for_irreversibility_sign_off(&change, true));
        assert_eq!(dispatch_phase(&change), AutostartPhase::Work);

        // Kickback invalidates the wait marker and returns dispatch phase to Prep.
        change.stamps.push(phase_stamp(
            StampFact::Kickback {
                reason: "rethink".into(),
                input: digest("change v1"),
                invalidated_plan: None,
                invalidated_reviews: crate::evidence::plan_review_only(),
            },
            13,
        ));
        assert_eq!(dispatch_phase(&change), AutostartPhase::Prep);
    }

    #[test]
    fn active_build_classified_irreversible_blocks_handoff_and_sign_off_survives_build_commits_but_not_revert()
     {
        let mut ev = todo(TodoKind::Change)
            .artifact(artifact_names::INPUT, "change v1")
            .artifact(artifact_names::IMPLEMENTATION_PLAN, "plan v1")
            .build();
        ev.stamps.push(phase_stamp(
            StampFact::BuildStarted {
                base: sha('a'),
                plan: Some(digest("plan v1")),
            },
            10,
        ));
        ev.stamps.push(irr_stamp(true, "migrates table", 11));
        assert!(waiting_for_irreversibility_sign_off(&ev, true));

        let ledger_blocked = derive_ledger(&ev, &Observations::default(), Vec::new(), true);
        assert!(matches!(
            &ledger_blocked.gates.integrate_review_gate,
            IntegrateGateStatus::Blocked { reasons }
                if reasons.iter().any(|r| r == "irreversibility sign-off required")
        ));

        // Human sign-off satisfies gate and survives build commits + build-lane artifacts.
        let prep_v1 = crate::evidence::preparation_digest(&ev.artifacts).unwrap();
        ev.stamps.push(sign_off_stamp(prep_v1.clone(), 12));
        ev.stamps
            .push(phase_stamp(StampFact::BuildComplete { head: sha('b') }, 13));
        ev.artifacts.push(crate::evidence::ArtifactHistory {
            name: crate::evidence::ArtifactName::new(artifact_names::REVIEW_FINDINGS),
            versions: vec![ArtifactVersion {
                digest: digest("review ok"),
                writer: Actor::Person { name: "rev".into() },
                created: jiff::Timestamp::from_second(1_800_000_030).unwrap(),
                derived_from: Vec::new(),
                sequence: 14,
                grounding: crate::evidence::Grounding::default(),
            }],
        });
        assert!(!irreversibility_sign_off_owed(&ev, true));
        assert!(!waiting_for_irreversibility_sign_off(&ev, true));
        let ledger_ok = derive_ledger(&ev, &Observations::default(), Vec::new(), true);
        assert_eq!(
            ledger_ok.gates.irreversibility_sign_off,
            ApprovalStatus::Approved {
                by: ApprovedBy::Human,
                target_digest: prep_v1.clone(),
            }
        );

        // Revise plan to v2 then revert content back to v1: sequence guard must still invalidate sign-off.
        let plan_hist = ev
            .artifacts
            .iter_mut()
            .find(|a| a.name.as_str() == artifact_names::IMPLEMENTATION_PLAN)
            .unwrap();
        plan_hist.versions.push(ArtifactVersion {
            digest: digest("plan v2"),
            writer: Actor::Person { name: "dev".into() },
            created: jiff::Timestamp::from_second(1_800_000_040).unwrap(),
            derived_from: Vec::new(),
            sequence: 15,
            grounding: crate::evidence::Grounding::default(),
        });
        plan_hist.versions.push(ArtifactVersion {
            digest: digest("plan v1"),
            writer: Actor::Person { name: "dev".into() },
            created: jiff::Timestamp::from_second(1_800_000_050).unwrap(),
            derived_from: Vec::new(),
            sequence: 16,
            grounding: crate::evidence::Grounding::default(),
        });
        assert_eq!(
            crate::evidence::preparation_digest(&ev.artifacts).as_ref(),
            Some(&prep_v1)
        );
        assert!(irreversibility_sign_off_owed(&ev, true));
        assert!(current_irreversibility_sign_off(&ev).is_none());
    }

    #[test]
    fn authorized_task_plan_invalidates_when_rewritten_even_with_earlier_bytes() {
        let mut ev = todo(TodoKind::Task)
            .artifact(artifact_names::TASK_PLAN, "plan v1")
            .build();
        let v1_digest = digest("plan v1");
        let v1_seq = ev
            .artifacts
            .last()
            .unwrap()
            .versions
            .last()
            .unwrap()
            .sequence;
        ev.stamps.push(phase_stamp(
            StampFact::Approval {
                gate: ApprovalGate::Task,
                by: ApprovedBy::Human,
                target: v1_digest.clone(),
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            v1_seq + 1,
        ));
        let auth = authorized_task_plan(&ev).unwrap();
        assert_eq!(auth.digest, v1_digest.to_string());
        assert_eq!(auth.sequence, v1_seq);

        // Append a new version reverting to identical bytes at a higher sequence.
        let hist = ev
            .artifacts
            .iter_mut()
            .find(|a| a.name.as_str() == artifact_names::TASK_PLAN)
            .unwrap();
        hist.versions.push(ArtifactVersion {
            digest: v1_digest,
            writer: Actor::Person { name: "dev".into() },
            created: jiff::Timestamp::from_second(1_800_000_050).unwrap(),
            derived_from: Vec::new(),
            sequence: v1_seq + 2,
            grounding: crate::evidence::Grounding::default(),
        });
        assert!(authorized_task_plan(&ev).is_none());
        assert!(!task_approval_satisfied(&ev));
    }

    #[test]
    fn delivered_holder_standing_ignores_slug_reuse_and_never_masks_same_name_live_todo() {
        let slug = TodoSlug::parse("reused-group").unwrap();
        let holder_id = crate::work::TodoId::parse(&"ab".repeat(16)).unwrap();
        let mut live_same_name = todo(TodoKind::Change).build();
        live_same_name.slug = slug.clone();

        let prereqs = vec![
            Prerequisite::DeliveredHolder {
                id: holder_id.clone(),
                slug: slug.clone(),
            },
            Prerequisite::DeliveredHolder {
                id: holder_id,
                slug: slug.clone(),
            },
            Prerequisite::Todo(slug.clone()),
        ];
        let mut lookups = 0usize;
        let result = standings(&prereqs, |requested| {
            lookups += 1;
            assert_eq!(requested, &slug);
            Ok::<_, std::convert::Infallible>(Some(live_same_name.clone()))
        })
        .unwrap();
        assert_eq!(lookups, 1);
        assert_eq!(
            result,
            vec![
                (slug.clone(), PrerequisiteStanding::Delivered),
                (slug, PrerequisiteStanding::Undelivered),
            ]
        );
    }

    #[test]
    fn prd_approval_gate_requires_current_independent_review_and_subsequent_human_approval() {
        let prd_verdict =
            |verdict: ReviewVerdict, actor: Actor, seq: u64| crate::evidence::StampRecord {
                source_comment_key: None,
                fact: StampFact::PreparationVerdict {
                    phase: PreparationReview::PrdReview,
                    verdict,
                    target: digest("prd-v1"),
                    report: digest("findings-v1"),
                },
                at: jiff::Timestamp::from_second(1_800_000_000 + seq as i64).unwrap(),
                actor,
                model: None,
                eval_fingerprint: None,
                role: None,
                human_involved: None,
                sequence: seq,
                model_provenance: Default::default(),
            };
        let human_approval = |seq: u64| crate::evidence::StampRecord {
            source_comment_key: None,
            fact: StampFact::Approval {
                gate: ApprovalGate::Prd,
                by: ApprovedBy::Human,
                target: digest("prd-v1"),
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            at: jiff::Timestamp::from_second(1_800_000_000 + seq as i64).unwrap(),
            actor: Actor::Session(session("orchestrator")),
            model: None,
            eval_fingerprint: None,
            role: None,
            human_involved: None,
            sequence: seq,
            model_provenance: Default::default(),
        };

        // 1. Human approval alone without prd_review does NOT satisfy the gate.
        let mut unreviewed = todo(TodoKind::Feature)
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::PRD_REVIEW_FINDINGS, "findings-v1")
            .build();
        unreviewed.stamps.push(human_approval(10));
        assert!(!prd_approval_satisfied(&unreviewed));
        assert!(prd_waiting_for_human_approval(&unreviewed).is_none());

        // 2. Non-independent reviewer (PRD writer, claimant, or Person) does NOT satisfy the gate.
        let mut self_reviewed = todo(TodoKind::Feature)
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::PRD_REVIEW_FINDINGS, "findings-v1")
            .claimed()
            .build();
        self_reviewed.stamps.push(prd_verdict(
            ReviewVerdict::Approve,
            Actor::Session(session("writer")),
            10,
        ));
        self_reviewed.stamps.push(human_approval(11));
        assert!(!prd_approval_satisfied(&self_reviewed));
        assert!(prd_waiting_for_human_approval(&self_reviewed).is_none());

        let mut person_reviewed = todo(TodoKind::Feature)
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::PRD_REVIEW_FINDINGS, "findings-v1")
            .build();
        person_reviewed.stamps.push(prd_verdict(
            ReviewVerdict::Approve,
            Actor::Person { name: "dev".into() },
            10,
        ));
        person_reviewed.stamps.push(human_approval(11));
        assert!(!prd_approval_satisfied(&person_reviewed));

        // 3. Premature human approval recorded BEFORE the independent review does NOT auto-activate.
        let mut out_of_order = todo(TodoKind::Feature)
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::PRD_REVIEW_FINDINGS, "findings-v1")
            .build();
        out_of_order.stamps.push(human_approval(10));
        out_of_order.stamps.push(prd_verdict(
            ReviewVerdict::Approve,
            Actor::Session(session("independent-prd-reviewer")),
            11,
        ));
        assert!(!prd_approval_satisfied(&out_of_order));
        assert_eq!(
            prd_waiting_for_human_approval(&out_of_order),
            Some(digest("prd-v1"))
        );

        // 4. Independent review followed by human approval satisfies the gate.
        let mut valid = todo(TodoKind::Feature)
            .artifact(artifact_names::PRD, "prd-v1")
            .artifact(artifact_names::PRD_REVIEW_FINDINGS, "findings-v1")
            .claimed()
            .build();
        valid.stamps.push(prd_verdict(
            ReviewVerdict::Approve,
            Actor::Session(session("independent-prd-reviewer")),
            10,
        ));
        assert_eq!(
            prd_waiting_for_human_approval(&valid),
            Some(digest("prd-v1"))
        );
        assert!(!prd_approval_satisfied(&valid));
        valid.stamps.push(human_approval(11));
        assert!(prd_approval_satisfied(&valid));
        assert!(prd_waiting_for_human_approval(&valid).is_none());

        // 5. Subsequent needs_work or rewritten findings closes the gate and finalize_handoff_pending.
        let head = sha('f');
        let observed = Observations {
            branch_head: Some(head.clone()),
            ..Default::default()
        };
        let mut with_finalize = valid.clone();
        with_finalize
            .stamps
            .push(phase_stamp(StampFact::FinalizeReady { commit: head }, 12));
        assert!(finalize_handoff_pending(&with_finalize, &observed));

        let mut after_needs_work = with_finalize.clone();
        after_needs_work.stamps.push(prd_verdict(
            ReviewVerdict::NeedsWork,
            Actor::Session(session("independent-prd-reviewer")),
            13,
        ));
        assert!(!prd_approval_satisfied(&after_needs_work));
        assert!(!finalize_handoff_pending(&after_needs_work, &observed));

        // 6. Reverting PRD to identical bytes at a higher sequence invalidates both review and approval.
        let mut reverted = valid.clone();
        let prd_hist = reverted
            .artifacts
            .iter_mut()
            .find(|a| a.name.as_str() == artifact_names::PRD)
            .unwrap();
        prd_hist.versions.push(ArtifactVersion {
            digest: digest("prd-v1"),
            writer: Actor::Session(session("writer")),
            created: jiff::Timestamp::from_second(1_800_000_020).unwrap(),
            derived_from: Vec::new(),
            sequence: 15,
            grounding: crate::evidence::Grounding::default(),
        });
        assert!(!prd_approval_satisfied(&reverted));
        assert!(current_prd_review(&reverted).is_err());

        // 7. Substantive PRD drift requires a PRD rewrite before a fresh review counts.
        let mut drifted = valid;
        drifted.stamps.push(phase_stamp(
            StampFact::DriftReviewed {
                artifact: crate::evidence::ArtifactName::new(artifact_names::PRD),
                class: DriftClass::Substantive,
                reason: "upstream changed".into(),
                examined: digest("prd-v1"),
                grounding: crate::evidence::Grounding::default(),
            },
            20,
        ));
        drifted.stamps.push(prd_verdict(
            ReviewVerdict::Approve,
            Actor::Session(session("independent-prd-reviewer")),
            21,
        ));
        drifted.stamps.push(human_approval(22));
        assert!(!prd_approval_satisfied(&drifted));
        assert!(current_prd_review(&drifted).is_err());
    }

    #[test]
    fn a_reserved_driver_without_a_session_leaves_the_placed_workspace_selected() {
        let driver = |number, placed: Option<&str>| RoleBinding {
            role: RoleName::parse("todo-owner").unwrap(),
            session: placed.map(session),
            worktree: placed.map(PathBuf::from),
            attempt: crate::work::Attempt {
                number,
                assignment: AssignmentKind::Driver,
                lane: Some(Lane::Work),
                branch: Some("add-login/work".to_owned()),
                ..Default::default()
            },
        };
        let mut ev = todo(TodoKind::Change).build();
        ev.bindings = vec![driver(1, Some("first")), driver(2, None)];
        ev.bindings[0].attempt.released_at = Some(jiff::Timestamp::UNIX_EPOCH);
        let selected = selected_workspace(&ev).map(|b| b.attempt.number);
        assert_eq!(selected, Some(1));
    }

    #[test]
    fn historical_diagnosis_settled_stamp_derives_ledger_without_settled_line() {
        let mut ev = todo(TodoKind::Bug)
            .artifact(artifact_names::DIAGNOSIS, "root cause")
            .build();
        ev.stamps.push(phase_stamp(
            StampFact::DiagnosisSettled {
                diagnosis: digest("root cause"),
            },
            5,
        ));
        let ledger = derive_ledger(&ev, &Observations::default(), Vec::new(), false);
        let json = serde_json::to_value(&ledger).unwrap();
        assert!(json.get("diagnosis_settled").is_none());
        let rendered = ledger.render_text();
        let review_section: Vec<&str> = rendered
            .lines()
            .skip_while(|line| *line != "reviews:")
            .take_while(|line| *line != "gates:")
            .collect();
        insta::assert_snapshot!(review_section.join("\n"), @r"
        reviews:
          none
        ");
    }
}
