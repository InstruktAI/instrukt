//! Post-effect bookkeeping and reconciliation for GitHub's native issue
//! primitives: organization Issue Types, sub-issues (`--group`), and
//! `blocked_by` issue dependencies (`--after`)
//! (`project/instrukt/spec/feature/work/github-record`,
//! `project/instrukt/spec/feature/work/state-database`).

use instrukt_core::ids::TodoSlug;
use instrukt_runner::interfaces::TodoKind;
use serde::{Deserialize, Serialize};

use super::_model::{TodoId, TodoRecord};
use super::_store::IssueRef;

/// The repository and bound issue identity a [`NativeIssueState`] describes.
/// Rebinding the source issue or moving repositories resets prior outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BoundSource {
    pub repository: String,
    pub issue: IssueRef,
}

/// Settled outcome for reflecting a todo's [`TodoKind`] via GitHub's native
/// Issue Types. Both variants settle steady-state work; only [`Self::Unavailable`]
/// emits the fallback `kind:<kind>` label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub(crate) enum NativeKindOutcome {
    /// GitHub confirmed the matching Issue Type on the bound issue.
    Applied { kind: TodoKind },
    /// This repository/organization cannot apply the matching Issue Type.
    Unavailable { kind: TodoKind },
}

/// One confirmed native relationship owned by Work, identified by both the
/// durable local todo identity and the remote issue's `(number, id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ConfirmedLink {
    pub target_id: TodoId,
    pub issue: IssueRef,
}

/// Which outgoing work-graph relationship a native link operation represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NativeRelation {
    Group,
    Prerequisite,
}

/// Whether a refused native link operation attempted to attach or detach a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NativeLinkOp {
    Attach,
    Detach,
}

/// A definitive refusal or missing-target outcome for one outgoing native
/// relationship, kept separately from `RefusedTarget::Issue` so presentation
/// writes cannot clear link refusals and unchanged refusals stay quiet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NativeLinkRefusal {
    pub relation: NativeRelation,
    pub op: NativeLinkOp,
    pub target_id: TodoId,
    pub target_slug: TodoSlug,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_issue: Option<IssueRef>,
    pub identity: String,
    pub detail: String,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Compact post-effect native issue outcomes stored in `reflections.native_issue`.
/// An empty value (`is_empty() == true`) is stored as SQL `NULL` and means no
/// native outcome is known yet (new issue or upgraded v60 row).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NativeIssueState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<BoundSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<NativeKindOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ConfirmedLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<ConfirmedLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refusals: Vec<NativeLinkRefusal>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub uncertain_parent: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub uncertain_blockers: bool,
}

impl NativeIssueState {
    /// Whether no native outcome is recorded yet (stored as SQL `NULL`).
    pub(crate) fn is_empty(&self) -> bool {
        self.source.is_none()
            && self.kind.is_none()
            && self.parent.is_none()
            && self.blockers.is_empty()
            && self.refusals.is_empty()
            && !self.uncertain_parent
            && !self.uncertain_blockers
    }

    /// Human-readable refusal reasons for currently active per-link refusals,
    /// distinguishing relation, operation, and target slug (`_session::status_of`).
    pub(crate) fn active_refusal_reasons(&self, record: &TodoRecord) -> Vec<String> {
        self.refusals
            .iter()
            .filter(|refusal| match (refusal.relation, refusal.op) {
                (NativeRelation::Group, NativeLinkOp::Attach) => record
                    .group
                    .as_ref()
                    .is_some_and(|group| group.id == refusal.target_id),
                (NativeRelation::Group, NativeLinkOp::Detach) => self
                    .parent
                    .as_ref()
                    .is_some_and(|parent| parent.target_id == refusal.target_id),
                (NativeRelation::Prerequisite, NativeLinkOp::Attach) => record
                    .after
                    .iter()
                    .any(|prereq| prereq.id == refusal.target_id),
                (NativeRelation::Prerequisite, NativeLinkOp::Detach) => self
                    .blockers
                    .iter()
                    .any(|blocker| blocker.target_id == refusal.target_id),
            })
            .map(|refusal| match (refusal.relation, refusal.op) {
                (NativeRelation::Group, NativeLinkOp::Attach) => {
                    format!(
                        "GitHub refused group link to `{}`: {}",
                        refusal.target_slug, refusal.detail
                    )
                }
                (NativeRelation::Group, NativeLinkOp::Detach) => {
                    format!(
                        "GitHub refused removing group link from `{}`: {}",
                        refusal.target_slug, refusal.detail
                    )
                }
                (NativeRelation::Prerequisite, NativeLinkOp::Attach) => {
                    format!(
                        "GitHub refused prerequisite link to `{}`: {}",
                        refusal.target_slug, refusal.detail
                    )
                }
                (NativeRelation::Prerequisite, NativeLinkOp::Detach) => {
                    format!(
                        "GitHub refused removing prerequisite link from `{}`: {}",
                        refusal.target_slug, refusal.detail
                    )
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{Actor, TodoStatus};
    use crate::work::_model::{SCHEMA, TodoRef};
    use crate::work::_session::{PendingReason, ReflectionStatus, status_of};
    use crate::work::_store::{LocalItem, ReflectionState};
    use instrukt_core::ids::ProjectSlug;
    use instrukt_runner::interfaces::CatchUp;

    fn sample_item() -> LocalItem {
        LocalItem {
            record: TodoRecord {
                schema: SCHEMA,
                id: TodoId::parse(&"11".repeat(16)).unwrap(),
                project: ProjectSlug::parse("demo").unwrap(),
                slug: TodoSlug::parse("item").unwrap(),
                prior_slugs: Vec::new(),
                kind: TodoKind::Change,
                status: TodoStatus::Active,
                created: jiff::Timestamp::UNIX_EPOCH,
                created_by: Actor::Person { name: "dev".into() },
                human_involved: None,
                revision: 2,
                sequence: 1,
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
            },
            reflection: ReflectionState {
                issue: Some(IssueRef {
                    number: 10,
                    id: 1000,
                }),
                remote_revision: Some(2),
                pending: false,
                ..ReflectionState::default()
            },
        }
    }

    #[test]
    fn settled_type_fallback_completes_while_active_link_refusal_reports_independently() {
        let mut item = sample_item();
        item.reflection.native_issue.kind = Some(NativeKindOutcome::Unavailable {
            kind: TodoKind::Change,
        });
        assert_eq!(status_of(&item), ReflectionStatus::Reflected);

        let missing_id = TodoId::parse(&"22".repeat(16)).unwrap();
        let missing_slug = TodoSlug::parse("missing-prereq").unwrap();
        item.record.after.push(TodoRef {
            id: missing_id.clone(),
            slug: missing_slug.clone(),
        });
        item.reflection
            .native_issue
            .refusals
            .push(NativeLinkRefusal {
                relation: NativeRelation::Prerequisite,
                op: NativeLinkOp::Attach,
                target_id: missing_id,
                target_slug: missing_slug,
                target_issue: None,
                identity: "sha256:missing".into(),
                detail: "target has no GitHub issue in this repository".into(),
            });
        assert_eq!(
            status_of(&item),
            ReflectionStatus::Pending(PendingReason::Failed(
                "GitHub refused prerequisite link to `missing-prereq`: target has no GitHub issue in this repository".into()
            ))
        );

        // Once the prerequisite is removed from the record, the superseded attach
        // refusal is no longer reported as active.
        item.record.after.clear();
        assert_eq!(status_of(&item), ReflectionStatus::Reflected);
    }
}
