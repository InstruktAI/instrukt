//! How a record is shown on GitHub (`github-record`, "Issues and visible
//! work"): the issue a person reads, its output labels and the artifact
//! type each artifact uses. The record itself is never carried there.

use instrukt_runner::interfaces::TodoKind;
use serde_json::{Value, json};

use super::_model::{TodoId, TodoRecord};
use crate::evidence::{TodoStatus, artifact_names};

/// The marker naming a todo's identity in its issue body.
const ISSUE_MARKER: &str = "<!-- instrukt:todo:";
const COMMENT_CLOSE: &str = " -->";

/// The label every reflected todo carries.
pub(crate) const TODO_LABEL: &str = "instrukt";

/// Prefix for fallback kind output labels (`kind:<kind>`).
const KIND_LABEL_PREFIX: &str = "kind:";

/// Whether `label` is a reserved fallback kind output label (`kind:<kind>`).
pub(crate) fn is_kind_output_label(label: &str) -> bool {
    label
        .strip_prefix(KIND_LABEL_PREFIX)
        .is_some_and(|k| TodoKind::ALL.iter().any(|kind| kind.as_str() == k))
}

/// The issue as the record shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IssueFields {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub closed: bool,
    pub state_reason: &'static str,
}

impl IssueFields {
    pub fn create_json(&self) -> Value {
        json!({"title": self.title, "body": self.body, "labels": self.labels})
    }

    pub fn update_json(&self) -> Value {
        json!({
            "title": self.title,
            "body": self.body,
            "labels": self.labels,
            "state": if self.closed { "closed" } else { "open" },
            "state_reason": self.state_reason,
        })
    }
}

/// A todo's record status as the issue and board show it: active,
/// iceboxed, held, delivered or withdrawn (a structural holder is active
/// work), never a workflow phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShownStatus {
    Active,
    Iceboxed,
    Held,
    Delivered,
    Withdrawn,
}

impl ShownStatus {
    /// The status shown for a todo in `status` with a hold set or not: a
    /// delivered, withdrawn or iceboxed todo shows that status whatever
    /// hold it retains; otherwise a hold shows as held.
    pub(crate) fn of(status: TodoStatus, held: bool) -> Self {
        match (status, held) {
            (TodoStatus::Delivered, _) => Self::Delivered,
            (TodoStatus::Removed, _) => Self::Withdrawn,
            (TodoStatus::Iceboxed, _) => Self::Iceboxed,
            (_, true) => Self::Held,
            (TodoStatus::Active | TodoStatus::StructuralHolder, false) => Self::Active,
        }
    }

    /// The word the issue body and the board's status field carry.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Iceboxed => "iceboxed",
            Self::Held => "held",
            Self::Delivered => "delivered",
            Self::Withdrawn => "withdrawn",
        }
    }
}

/// How many hex characters of an evidence digest the issue shows beside an
/// open gate.
pub(crate) const SHOWN_DIGEST: usize = 12;

/// The hex of a digest an approval prefix is compared with.
pub(crate) fn digest_hex(digest: &crate::evidence::ContentDigest) -> &str {
    digest
        .as_str()
        .strip_prefix("sha256:")
        .unwrap_or(digest.as_str())
}

/// The prefix the issue shows beside an open gate.
pub(crate) fn shown_digest(digest: &crate::evidence::ContentDigest) -> &str {
    let hex = digest_hex(digest);
    &hex[..hex.len().min(SHOWN_DIGEST)]
}

/// The record's status as the issue and board show it.
pub(crate) fn record_status(record: &TodoRecord) -> ShownStatus {
    ShownStatus::of(record.status, record.hold.is_some())
}

/// How native GitHub Issue Types and relationship links shape the rendered
/// issue labels and fallback description lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NativePresentation {
    /// Emit the fallback `kind:<kind>` label when true; omit when a native
    /// Issue Type is applied or on initial creation before type confirmation.
    pub emit_kind_label: bool,
    /// Fallback `**Group:**` slug shown only when native sub-issue linking is
    /// unavailable or refused.
    pub fallback_group: Option<String>,
    /// Fallback `**Prerequisites:**` slugs (in record order) shown only for
    /// prerequisites whose native `blocked_by` link is unavailable or refused.
    pub fallback_prerequisites: Vec<String>,
}

/// The output labels `record` carries on GitHub when `waiting_sign_off` is
/// already known (one sign-off computation per issue rendering).
pub(crate) fn output_labels(
    record: &TodoRecord,
    waiting_sign_off: bool,
    emit_kind_label: bool,
) -> Vec<String> {
    let mut labels = vec![TODO_LABEL.to_owned()];
    if emit_kind_label {
        labels.push(format!("{KIND_LABEL_PREFIX}{}", record.kind));
    }
    labels.push(format!("status:{}", status_name(record.status)));
    if record.hold.is_some() {
        labels.push("on-hold".to_owned());
    }
    if waiting_sign_off {
        labels.push(super::_reflect::NEEDS_SIGN_OFF_LABEL.to_owned());
    }
    labels
}

/// The output labels `record` carries on GitHub, computing the
/// irreversibility sign-off wait once without rendering the issue body.
pub(crate) fn expected_output_labels(
    record: &TodoRecord,
    irreversible_sign_off: bool,
    emit_kind_label: bool,
) -> Vec<String> {
    let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
    let waiting_sign_off =
        crate::workflow::waiting_for_irreversibility_sign_off(&evidence, irreversible_sign_off);
    output_labels(record, waiting_sign_off, emit_kind_label)
}

/// The issue of `record`, optionally carrying the publishable Markdown link
/// to the claiming orchestrator's conversation (`github-record`, UC-GR19) and
/// native-first fallback presentation (`UC-GR20`..`UC-GR22`).
pub(crate) fn issue_with_orchestrator_link(
    record: &TodoRecord,
    irreversible_sign_off: bool,
    orchestrator_link: Option<&str>,
    native: &NativePresentation,
) -> IssueFields {
    let mut lines = vec![format!("{ISSUE_MARKER}{}{COMMENT_CLOSE}", record.id)];
    // The record's status, never a workflow phase.
    let status = record_status(record).as_str();
    lines.push(format!("**Kind:** {} · **Status:** {status}", record.kind));
    if let Some(link) = orchestrator_link {
        lines.push(format!("**Orchestrator:** [Open conversation]({link})"));
    }
    if let Some(hold) = &record.hold {
        lines.push(format!("**On hold:** {}", hold.reason));
    }
    let evidence = super::_ports::to_evidence(record.clone(), Vec::new());
    let waiting_sign_off =
        crate::workflow::waiting_for_irreversibility_sign_off(&evidence, irreversible_sign_off);
    for (gate, digest) in open_gates(record, &evidence, waiting_sign_off) {
        let shown = shown_digest(&digest);
        lines.push(format!("**Awaiting approval:** {gate} `{shown}`"));
    }
    if let Some(group) = &native.fallback_group {
        lines.push(format!("**Group:** {group}"));
    }
    if !native.fallback_prerequisites.is_empty() {
        lines.push(format!(
            "**Prerequisites:** {}",
            native.fallback_prerequisites.join(", ")
        ));
    }
    if let Some(delivery) = &record.delivery {
        lines.push(format!("**Delivered in:** {}", delivery.commit));
    }
    let intent = record
        .artifact(artifact_names::INPUT)
        .and_then(|a| a.versions.last())
        .and_then(|v| v.content.as_deref());
    if let Some(intent) = intent {
        lines.push(String::new());
        lines.push("## Intent".to_owned());
        lines.push(String::new());
        lines.push(intent.trim_end().to_owned());
    }
    let labels = output_labels(record, waiting_sign_off, native.emit_kind_label);
    let (closed, state_reason) = match record.status {
        TodoStatus::Delivered => (true, "completed"),
        TodoStatus::Removed => (true, "not_planned"),
        _ => (false, "reopened"),
    };
    IssueFields {
        title: record.slug.to_string(),
        body: lines.join("\n") + "\n",
        labels,
        closed,
        state_reason,
    }
}

/// The identity an issue body names, if it is a reflected todo's.
pub(crate) fn issue_identity(body: &str) -> Option<TodoId> {
    body.lines().find_map(|line| {
        line.trim()
            .strip_prefix(ISSUE_MARKER)?
            .strip_suffix(COMMENT_CLOSE)
            .and_then(TodoId::parse)
    })
}

/// The artifact type an artifact uses: plans use the provider's plan
/// capability, everything else its document capability.
pub(crate) fn artifact_type(name: &str) -> &'static str {
    match name {
        artifact_names::IMPLEMENTATION_PLAN | artifact_names::TASK_PLAN => "plan",
        _ => "generic",
    }
}

/// The approval gates whose current evidence waits on a person: a PRD once
/// independently reviewed, a task's plan, and (while waiting) irreversibility
/// sign-off.
fn open_gates(
    record: &TodoRecord,
    evidence: &crate::evidence::TodoEvidence,
    waiting_sign_off: bool,
) -> Vec<(&'static str, crate::evidence::ContentDigest)> {
    let mut open = Vec::new();
    if record.status != TodoStatus::Active {
        return open;
    }
    if let Some(prd) = crate::workflow::prd_waiting_for_human_approval(evidence) {
        open.push(("prd", prd));
    }
    if record.kind == TodoKind::Task
        && let Some(plan) = record.current_digest(artifact_names::TASK_PLAN)
        && !crate::workflow::task_approval_satisfied(evidence)
    {
        open.push(("task", plan.clone()));
    }
    if waiting_sign_off
        && let Some(digest) = crate::evidence::preparation_digest(&evidence.artifacts)
    {
        open.push(("irreversibility", digest));
    }
    open
}

/// Every `TodoStatus` variant, paired with [`status_name`] so output-label
/// classification derives from the same names [`output_labels`] emits.
pub(crate) const ALL_STATUSES: [TodoStatus; 5] = [
    TodoStatus::Active,
    TodoStatus::Iceboxed,
    TodoStatus::StructuralHolder,
    TodoStatus::Delivered,
    TodoStatus::Removed,
];

pub(crate) fn status_name(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Active => "active",
        TodoStatus::Iceboxed => "iceboxed",
        TodoStatus::StructuralHolder => "holder",
        TodoStatus::Delivered => "delivered",
        TodoStatus::Removed => "removed",
    }
}

/// Whether `kind` delivers repository work (and so has a pull request).
pub(crate) fn is_repository_work(kind: TodoKind) -> bool {
    !matches!(kind, TodoKind::Task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::Actor;
    use instrukt_core::ids::{ProjectSlug, TodoSlug};
    use instrukt_runner::interfaces::CatchUp;

    fn record() -> TodoRecord {
        TodoRecord {
            schema: super::super::_model::SCHEMA,
            id: TodoId::parse(&"ab".repeat(16)).unwrap(),
            project: ProjectSlug::parse("demo").unwrap(),
            slug: TodoSlug::parse("depth").unwrap(),
            prior_slugs: Vec::new(),
            kind: TodoKind::Bug,
            status: TodoStatus::Active,
            created: "2026-11-03T10:00:00Z".parse().unwrap(),
            created_by: Actor::Person {
                name: "<dev> & co".into(),
            },
            human_involved: None,
            revision: 3,
            sequence: 0,
            artifacts: Vec::new(),
            stamps: Vec::new(),
            claim: None,
            bindings: Vec::new(),
            hold: None,
            hold_history: Vec::new(),
            label_actions: Vec::new(),
            after: Vec::new(),
            group: None,
            schedule: None,
            catch_up: CatchUp::Once,
            branch: None,
            delivery: None,
            removal: None,
        }
    }

    #[test]
    fn an_issue_body_names_the_identity_it_reflects() {
        let record = record();
        let fallback = NativePresentation {
            emit_kind_label: true,
            ..NativePresentation::default()
        };
        assert_eq!(
            issue_identity(&issue_with_orchestrator_link(&record, false, None, &fallback).body),
            Some(record.id)
        );
        assert_eq!(issue_identity("no marker"), None);
    }

    #[test]
    fn withdrawn_and_delivered_work_closes_its_issue_with_its_reason() {
        let mut record = record();
        let fallback = NativePresentation {
            emit_kind_label: true,
            ..NativePresentation::default()
        };
        record.status = TodoStatus::Removed;
        let removed = issue_with_orchestrator_link(&record, false, None, &fallback);
        assert!(removed.closed);
        assert_eq!(removed.state_reason, "not_planned");
        record.status = TodoStatus::Delivered;
        assert_eq!(
            issue_with_orchestrator_link(&record, false, None, &fallback).state_reason,
            "completed"
        );
        record.status = TodoStatus::Active;
        assert!(!issue_with_orchestrator_link(&record, false, None, &fallback).closed);
    }

    #[test]
    fn waiting_irreversibility_sign_off_emits_label_and_open_gate_digest() {
        use super::super::_model::{Artifact, Version};
        use crate::evidence::{
            ArtifactName, ContentDigest, Grounding, ModelProvenance, PreparationReview,
            ReviewVerdict, StampFact, StampRecord,
        };

        let mut record = record();
        let plan_digest = ContentDigest::of("plan v1");
        let report_digest = ContentDigest::of("ok");
        record.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::IMPLEMENTATION_PLAN),
            address: None,
            versions: vec![Version {
                digest: plan_digest.clone(),
                writer: Actor::Person { name: "dev".into() },
                created: "2026-11-03T10:01:00Z".parse().unwrap(),
                derived_from: Vec::new(),
                sequence: 1,
                grounding: Grounding::default(),
                remote: None,
                content: Some("plan v1".into()),
            }],
        });
        record.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::PLAN_REVIEW_FINDINGS),
            address: None,
            versions: vec![Version {
                digest: report_digest.clone(),
                writer: Actor::Person { name: "dev".into() },
                created: "2026-11-03T10:01:30Z".parse().unwrap(),
                derived_from: Vec::new(),
                sequence: 2,
                grounding: Grounding::default(),
                remote: None,
                content: Some("ok".into()),
            }],
        });
        record.stamps.push(StampRecord {
            sequence: 3,
            fact: StampFact::PreparationVerdict {
                phase: PreparationReview::PlanReview,
                verdict: ReviewVerdict::Approve,
                target: plan_digest,
                report: report_digest,
            },
            at: "2026-11-03T10:02:00Z".parse().unwrap(),
            actor: Actor::Person { name: "dev".into() },
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        record.stamps.push(StampRecord {
            sequence: 4,
            fact: StampFact::Irreversibility {
                irreversible: true,
                reason: "drops column".into(),
            },
            at: "2026-11-03T10:03:00Z".parse().unwrap(),
            actor: Actor::Person { name: "dev".into() },
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        let prep_digest =
            crate::evidence::preparation_digest(&super::super::_ops::artifact_histories(&record))
                .unwrap();
        record.stamps.push(StampRecord {
            sequence: 5,
            fact: StampFact::IrreversibilityWait {
                target: prep_digest,
            },
            at: "2026-11-03T10:04:00Z".parse().unwrap(),
            actor: Actor::Person { name: "dev".into() },
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        record.sequence = 5;

        let fallback = NativePresentation {
            emit_kind_label: true,
            ..NativePresentation::default()
        };
        let off = issue_with_orchestrator_link(&record, false, None, &fallback);
        assert!(!off.labels.contains(&"needs-sign-off".to_owned()));
        assert_eq!(off.labels, expected_output_labels(&record, false, true));
        insta::assert_snapshot!(off.body, @"
        <!-- instrukt:todo:abababababababababababababababab -->
        **Kind:** bug · **Status:** active
        ");

        let on = issue_with_orchestrator_link(&record, true, None, &fallback);
        let evidence = super::super::_ports::to_evidence(record.clone(), Vec::new());
        let expected_digest = crate::evidence::preparation_digest(&evidence.artifacts).unwrap();
        assert_eq!(
            open_gates(&record, &evidence, true),
            vec![("irreversibility", expected_digest)]
        );
        assert!(on.labels.contains(&"needs-sign-off".to_owned()));
        assert_eq!(on.labels, expected_output_labels(&record, true, true));
        insta::assert_snapshot!(on.body, @"
        <!-- instrukt:todo:abababababababababababababababab -->
        **Kind:** bug · **Status:** active
        **Awaiting approval:** irreversibility `88b4311694cd`
        ");
    }

    #[test]
    fn prd_awaiting_approval_line_appears_only_after_independent_prd_review() {
        use super::super::_model::{Artifact, Version};
        use crate::evidence::{
            ApprovalGate, ApprovedBy, ArtifactName, ContentDigest, Grounding, ModelProvenance,
            PreparationReview, ReviewVerdict, StampFact, StampRecord,
        };
        use instrukt_core::ids::SessionRef;

        let mut record = record();
        record.kind = TodoKind::Feature;
        let prd_digest = ContentDigest::of("prd v1");
        let findings_digest = ContentDigest::of("ok");
        record.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::PRD),
            address: None,
            versions: vec![Version {
                digest: prd_digest.clone(),
                writer: Actor::Session(SessionRef::parse("t3:author-1").unwrap()),
                created: "2026-11-03T10:01:00Z".parse().unwrap(),
                derived_from: Vec::new(),
                sequence: 1,
                grounding: Grounding::default(),
                remote: None,
                content: Some("prd v1".into()),
            }],
        });
        record.sequence = 1;
        let fallback = NativePresentation {
            emit_kind_label: true,
            ..NativePresentation::default()
        };

        // Unreviewed PRD does not emit `**Awaiting approval:** prd`.
        let unreviewed = issue_with_orchestrator_link(&record, false, None, &fallback);
        assert!(!unreviewed.body.contains("**Awaiting approval:** prd"));

        // Non-independent (author) prd_review does not emit `**Awaiting approval:** prd`.
        record.artifacts.push(Artifact {
            name: ArtifactName::new(artifact_names::PRD_REVIEW_FINDINGS),
            address: None,
            versions: vec![Version {
                digest: findings_digest.clone(),
                writer: Actor::Session(SessionRef::parse("t3:author-1").unwrap()),
                created: "2026-11-03T10:01:30Z".parse().unwrap(),
                derived_from: Vec::new(),
                sequence: 2,
                grounding: Grounding::default(),
                remote: None,
                content: Some("ok".into()),
            }],
        });
        record.stamps.push(StampRecord {
            sequence: 3,
            fact: StampFact::PreparationVerdict {
                phase: PreparationReview::PrdReview,
                verdict: ReviewVerdict::Approve,
                target: prd_digest.clone(),
                report: findings_digest.clone(),
            },
            at: "2026-11-03T10:02:00Z".parse().unwrap(),
            actor: Actor::Session(SessionRef::parse("t3:author-1").unwrap()),
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        let self_reviewed = issue_with_orchestrator_link(&record, false, None, &fallback);
        assert!(!self_reviewed.body.contains("**Awaiting approval:** prd"));

        // Independent reviewer's approve emits `**Awaiting approval:** prd`.
        record.stamps.push(StampRecord {
            sequence: 4,
            fact: StampFact::PreparationVerdict {
                phase: PreparationReview::PrdReview,
                verdict: ReviewVerdict::Approve,
                target: prd_digest.clone(),
                report: findings_digest,
            },
            at: "2026-11-03T10:03:00Z".parse().unwrap(),
            actor: Actor::Session(SessionRef::parse("t3:prd-reviewer-1").unwrap()),
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        let reviewed = issue_with_orchestrator_link(&record, false, None, &fallback);
        assert!(reviewed.body.contains("**Awaiting approval:** prd"));

        // Peer approval does NOT clear `**Awaiting approval:** prd`.
        record.stamps.push(StampRecord {
            sequence: 5,
            fact: StampFact::Approval {
                gate: ApprovalGate::Prd,
                by: ApprovedBy::Peer,
                target: prd_digest.clone(),
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            at: "2026-11-03T10:04:00Z".parse().unwrap(),
            actor: Actor::Session(SessionRef::parse("t3:peer-1").unwrap()),
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        let peer_only = issue_with_orchestrator_link(&record, false, None, &fallback);
        assert!(peer_only.body.contains("**Awaiting approval:** prd"));

        // Subsequent human approval clears `**Awaiting approval:** prd`.
        record.stamps.push(StampRecord {
            sequence: 6,
            fact: StampFact::Approval {
                gate: ApprovalGate::Prd,
                by: ApprovedBy::Human,
                target: prd_digest,
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: None,
                source_comment_url: None,
                writers: None,
                source_action: None,
            },
            at: "2026-11-03T10:05:00Z".parse().unwrap(),
            actor: Actor::Session(SessionRef::parse("t3:author-1").unwrap()),
            role: None,
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
            eval_fingerprint: None,
            human_involved: None,
            source_comment_key: None,
        });
        let approved = issue_with_orchestrator_link(&record, false, None, &fallback);
        assert!(!approved.body.contains("**Awaiting approval:** prd"));
    }
}
