//! Post-effect bookkeeping and reconciliation for GitHub's native issue
//! primitives: organization Issue Types, sub-issues (`--group`), and
//! `blocked_by` issue dependencies (`--after`)
//! (`project/instrukt/spec/feature/work/github-record`,
//! `project/instrukt/spec/feature/work/state-database`).

use std::collections::{BTreeSet, HashMap, HashSet};

use instrukt_core::ids::TodoSlug;
use instrukt_runner::interfaces::TodoKind;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::_github::{GitHub, GitHubError};
use super::_model::{TodoId, TodoRecord, TodoRef};
use super::_reflect;
use super::_store::{IssueRef, LocalItem, RefusedTarget};

const MISSING_TARGET_DETAIL: &str = "target has no GitHub issue in this repository";

/// The repository and bound issue identity a [`NativeIssueState`] describes.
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
    Applied { kind: TodoKind },
    Unavailable { kind: TodoKind },
}

/// One confirmed native relationship owned by Work, identified by both the
/// durable local todo identity and the remote issue's `(number, id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ConfirmedLink {
    pub target_id: TodoId,
    pub issue: IssueRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NativeRelation {
    Group,
    Prerequisite,
}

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
/// Empty state is stored as SQL `NULL` (unobserved on creation or upgrade).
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
    pub(crate) fn is_empty(&self) -> bool {
        self.source.is_none()
            && self.kind.is_none()
            && self.parent.is_none()
            && self.blockers.is_empty()
            && self.refusals.is_empty()
            && !self.uncertain_parent
            && !self.uncertain_blockers
    }

    pub(crate) fn is_bound_to(&self, repository: &str, issue: IssueRef) -> bool {
        self.source
            .as_ref()
            .is_some_and(|bound| bound.repository == repository && bound.issue == issue)
    }

    /// Whether `refusal` still applies to `record` and the currently confirmed
    /// links retained on `self` (single owner shared by status reporting and
    /// reconciliation retirement).
    fn refusal_applies_to_record(&self, refusal: &NativeLinkRefusal, record: &TodoRecord) -> bool {
        match (refusal.relation, refusal.op) {
            (NativeRelation::Group, NativeLinkOp::Attach) => record
                .group
                .as_ref()
                .is_some_and(|g| g.id == refusal.target_id),
            (NativeRelation::Group, NativeLinkOp::Detach) => {
                self.parent.as_ref().is_some_and(|p| {
                    p.target_id == refusal.target_id && Some(p.issue) == refusal.target_issue
                })
            }
            (NativeRelation::Prerequisite, NativeLinkOp::Attach) => {
                record.after.iter().any(|p| p.id == refusal.target_id)
            }
            (NativeRelation::Prerequisite, NativeLinkOp::Detach) => self
                .blockers
                .iter()
                .any(|b| b.target_id == refusal.target_id && Some(b.issue) == refusal.target_issue),
        }
    }

    /// Human-readable refusal reasons for currently active per-link refusals,
    /// distinguishing relation, operation, and target slug (`_session::status_of`).
    pub(crate) fn active_refusal_reasons(&self, record: &TodoRecord) -> Vec<String> {
        self.refusals
            .iter()
            .filter(|r| self.refusal_applies_to_record(r, record))
            .map(|r| {
                let (verb, noun, prep) = match (r.relation, r.op) {
                    (NativeRelation::Group, NativeLinkOp::Attach) => ("", "group link", "to"),
                    (NativeRelation::Group, NativeLinkOp::Detach) => {
                        ("removing ", "group link", "from")
                    }
                    (NativeRelation::Prerequisite, NativeLinkOp::Attach) => {
                        ("", "prerequisite link", "to")
                    }
                    (NativeRelation::Prerequisite, NativeLinkOp::Detach) => {
                        ("removing ", "prerequisite link", "from")
                    }
                };
                if r.target_issue.is_none() {
                    format!(
                        "cannot reflect {verb}{noun} {prep} `{}`: {}",
                        r.target_slug, r.detail
                    )
                } else {
                    format!(
                        "GitHub refused {verb}{noun} {prep} `{}`: {}",
                        r.target_slug, r.detail
                    )
                }
            })
            .collect()
    }

    fn has_refusal(
        &self,
        key: (NativeRelation, NativeLinkOp, &TodoId, Option<IssueRef>),
        identity: &str,
    ) -> bool {
        self.refusals.iter().any(|r| {
            (r.relation, r.op, &r.target_id, r.target_issue) == key && r.identity == identity
        })
    }

    fn set_refusal(&mut self, refusal: NativeLinkRefusal) {
        self.refusals.retain(|r| {
            !(r.relation == refusal.relation
                && r.op == refusal.op
                && r.target_id == refusal.target_id)
        });
        self.refusals.push(refusal);
    }

    fn clear_refusal(&mut self, relation: NativeRelation, op: NativeLinkOp, target_id: &TodoId) {
        self.refusals
            .retain(|r| !(r.relation == relation && r.op == op && &r.target_id == target_id));
    }

    fn confirm_parent(&mut self, target_id: TodoId, issue: IssueRef) {
        self.parent = Some(ConfirmedLink { target_id, issue });
        self.refusals
            .retain(|r| r.relation != NativeRelation::Group);
    }

    fn clear_parent(&mut self, target_id: &TodoId) {
        self.parent = None;
        self.clear_refusal(NativeRelation::Group, NativeLinkOp::Detach, target_id);
    }

    fn clear_blocker(&mut self, confirmed: &ConfirmedLink) {
        self.blockers.retain(|b| b != confirmed);
        self.clear_refusal(
            NativeRelation::Prerequisite,
            NativeLinkOp::Detach,
            &confirmed.target_id,
        );
    }

    fn confirm_blocker(&mut self, target_id: TodoId, issue: IssueRef) {
        if !self
            .blockers
            .iter()
            .any(|b| b.target_id == target_id && b.issue == issue)
        {
            self.blockers.push(ConfirmedLink {
                target_id: target_id.clone(),
                issue,
            });
        }
        self.clear_refusal(
            NativeRelation::Prerequisite,
            NativeLinkOp::Attach,
            &target_id,
        );
    }
}

/// Maps every [`TodoKind`] exhaustively to GitHub's organization Issue Type name.
pub(crate) fn github_type_name(kind: TodoKind) -> &'static str {
    match kind {
        TodoKind::Feature => "Feature",
        TodoKind::Change => "Change",
        TodoKind::Bug => "Bug",
        TodoKind::Task => "Task",
    }
}

/// Resolution of a local target todo's GitHub issue within the current pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetState {
    Bound { issue: IssueRef, verified: bool },
    PendingCreation,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetEntry {
    pub state: TargetState,
    pub slug: TodoSlug,
}

/// Project-wide snapshot of target todo bindings used for pure native diffing.
#[derive(Debug, Clone, Default)]
pub(crate) struct TargetCatalog {
    pub(crate) entries: HashMap<TodoId, TargetEntry>,
}

impl TargetCatalog {
    pub(crate) fn from_items(items: &[LocalItem], repository: &str) -> Self {
        let mut entries = HashMap::with_capacity(items.len());
        for item in items {
            entries.insert(
                item.record.id.clone(),
                TargetEntry {
                    state: target_state_of(item, repository),
                    slug: item.record.slug.clone(),
                },
            );
        }
        Self { entries }
    }

    pub(crate) fn state(&self, id: &TodoId) -> TargetState {
        self.entries
            .get(id)
            .map_or(TargetState::Unavailable, |e| e.state)
    }

    pub(crate) fn slug_or<'a>(&'a self, id: &TodoId, fallback: &'a TodoSlug) -> &'a TodoSlug {
        self.entries.get(id).map_or(fallback, |e| &e.slug)
    }

    fn slug_for<'a>(
        &'a self,
        id: &TodoId,
        refusals: &'a [NativeLinkRefusal],
        fallback: &'a TodoSlug,
    ) -> &'a TodoSlug {
        if let Some(entry) = self.entries.get(id) {
            return &entry.slug;
        }
        refusals
            .iter()
            .find(|r| &r.target_id == id)
            .map_or(fallback, |r| &r.target_slug)
    }

    pub(crate) fn update_from_item(&mut self, item: &LocalItem, repository: &str) {
        self.entries.insert(
            item.record.id.clone(),
            TargetEntry {
                state: target_state_of(item, repository),
                slug: item.record.slug.clone(),
            },
        );
    }
}

/// Derives the native-first issue presentation from the reconciled `state` and
/// current `catalog`:
/// - `kind:<kind>` is emitted only when `state.kind` settled to `Unavailable`.
/// - `**Group:**` is emitted only when the group is unavailable or refused
///   (never when natively linked or waiting on pending parent creation).
/// - `**Prerequisites:**` lists only unavailable or refused prerequisites in
///   record order (omitting natively linked and pending-creation targets).
pub(crate) fn presentation_for(
    record: &TodoRecord,
    state: &NativeIssueState,
    catalog: &TargetCatalog,
) -> super::_envelope::NativePresentation {
    let emit_kind_label = matches!(
        state.kind,
        Some(NativeKindOutcome::Unavailable { kind }) if kind == record.kind
    );
    let fallback_group = record.group.as_ref().and_then(|group| {
        let confirmed = state.parent.as_ref().is_some_and(|p| {
            p.target_id == group.id
                && matches!(catalog.state(&group.id), TargetState::Bound { issue, .. } if issue == p.issue)
        });
        if confirmed {
            return None;
        }
        let refused = state.refusals.iter().any(|r| {
            r.relation == NativeRelation::Group
                && r.op == NativeLinkOp::Attach
                && r.target_id == group.id
        });
        if refused || catalog.state(&group.id) == TargetState::Unavailable {
            Some(catalog.slug_or(&group.id, &group.slug).to_string())
        } else {
            None
        }
    });
    let mut fallback_prerequisites = Vec::new();
    for prereq in distinct_prerequisites(&record.after) {
        let confirmed = state.blockers.iter().any(|b| {
            b.target_id == prereq.id
                && matches!(catalog.state(&prereq.id), TargetState::Bound { issue, .. } if issue == b.issue)
        });
        if confirmed {
            continue;
        }
        let refused = state.refusals.iter().any(|r| {
            r.relation == NativeRelation::Prerequisite
                && r.op == NativeLinkOp::Attach
                && r.target_id == prereq.id
        });
        if refused || catalog.state(&prereq.id) == TargetState::Unavailable {
            fallback_prerequisites.push(catalog.slug_or(&prereq.id, &prereq.slug).to_string());
        }
    }
    super::_envelope::NativePresentation {
        emit_kind_label,
        fallback_group,
        fallback_prerequisites,
    }
}

/// The settled `kind:<kind>` label expectation for inbound output-label drift
/// checks: `Some(false)` when native Issue Type is confirmed applied,
/// `Some(true)` when native Issue Type is confirmed unavailable, and `None`
/// when the type decision is unsettled or reopened so `native_sync_owed`
/// reconciles the type without forcing a redundant presentation PATCH.
pub(crate) fn settled_kind_label_choice(state: &NativeIssueState, kind: TodoKind) -> Option<bool> {
    match state.kind {
        Some(NativeKindOutcome::Applied { kind: k }) if k == kind => Some(false),
        Some(NativeKindOutcome::Unavailable { kind: k }) if k == kind => Some(true),
        _ => None,
    }
}

/// Updates `state.kind` from a fresh inbound issue snapshot:
/// - When GitHub reports the expected type and `state` is empty or bound to
///   `(repository, issue)`, binds `state.source` and confirms `Applied`
///   (superseding cached `Unavailable`).
/// - When `state` is bound to `(repository, issue)` and GitHub does not report
///   the expected type:
///   - A confirmed `Applied` type that changed or cleared on GitHub reopens
///     `state.kind = None` so `native_sync_owed` re-applies it on flush without
///     forcing a body/labels PATCH when presentation is unchanged.
///   - A settled `Unavailable` state reopens `state.kind = None` whenever
///     GitHub reports any non-matching remote Issue Type so `reconcile_kind`
///     clears the contradicting type on flush; an absent remote type leaves
///     `Unavailable` settled.
pub(crate) fn observe_remote_type(
    state: &mut NativeIssueState,
    repository: &str,
    issue: IssueRef,
    kind: TodoKind,
    snapshot: &Value,
) {
    let expected = github_type_name(kind);
    let observed = snapshot["type"]["name"].as_str();
    if observed == Some(expected) {
        if state.is_empty() || state.is_bound_to(repository, issue) {
            state.source = Some(BoundSource {
                repository: repository.to_owned(),
                issue,
            });
            state.kind = Some(NativeKindOutcome::Applied { kind });
        }
    } else if state.is_bound_to(repository, issue)
        && (state.kind == Some(NativeKindOutcome::Applied { kind })
            || (observed.is_some() && state.kind == Some(NativeKindOutcome::Unavailable { kind })))
    {
        state.kind = None;
    }
}

fn target_state_of(item: &LocalItem, repository: &str) -> TargetState {
    if let Some(issue) = item.reflection.issue {
        return TargetState::Bound {
            issue,
            verified: item.reflection.native_issue.is_bound_to(repository, issue),
        };
    }
    let creation_refused = item
        .reflection
        .refusals
        .iter()
        .any(|refusal| refusal.target == RefusedTarget::Issue);
    if item.record.is_live() && item.reflection.pending && !creation_refused {
        TargetState::PendingCreation
    } else {
        TargetState::Unavailable
    }
}

/// Pass-level cache of validated GitHub issue endpoints in the current repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EndpointCheck {
    Valid(IssueRef),
    NotFound(String),
    WrongObject(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativePlan {
    pub kind: Option<TodoKind>,
    pub parent: ParentAction,
    pub uncertain_blockers: bool,
    pub blocker_detaches: Vec<(ConfirmedLink, TodoSlug)>,
    pub blocker_attaches: Vec<(TodoId, TodoSlug, IssueRef, bool)>,
    pub blocker_missing: Vec<(TodoId, TodoSlug)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParentAction {
    None,
    ReconcileUncertain,
    Attach {
        target_id: TodoId,
        target_slug: TodoSlug,
        target_issue: IssueRef,
        verified: bool,
        replace_parent: bool,
    },
    Detach {
        confirmed: ConfirmedLink,
        target_slug: TodoSlug,
    },
    RecordMissing {
        target_id: TodoId,
        target_slug: TodoSlug,
        detach_old: Option<(ConfirmedLink, TodoSlug)>,
    },
}

impl NativePlan {
    pub(crate) fn has_work(&self) -> bool {
        self.kind.is_some()
            || !matches!(self.parent, ParentAction::None)
            || self.uncertain_blockers
            || !self.blocker_detaches.is_empty()
            || !self.blocker_attaches.is_empty()
            || !self.blocker_missing.is_empty()
    }
}

fn parent_attach_id(parent: IssueRef, child: IssueRef) -> String {
    _reflect::request_identity(
        "POST",
        &format!("/issues/{}/sub_issues", parent.number),
        &json!({"parent_id": parent.id, "sub_issue_id": child.id, "child_number": child.number}),
        None,
    )
}

fn parent_detach_id(old_parent: IssueRef, child: IssueRef) -> String {
    _reflect::request_identity(
        "DELETE",
        &format!("/issues/{}/sub_issue", old_parent.number),
        &json!({"parent_id": old_parent.id, "sub_issue_id": child.id, "child_number": child.number}),
        None,
    )
}

fn blocker_attach_id(dependent: IssueRef, blocker: IssueRef) -> String {
    _reflect::request_identity(
        "POST",
        &format!("/issues/{}/dependencies/blocked_by", dependent.number),
        &json!({"dependent_id": dependent.id, "issue_id": blocker.id, "blocker_number": blocker.number}),
        None,
    )
}

fn blocker_detach_id(dependent: IssueRef, blocker: IssueRef) -> String {
    _reflect::request_identity(
        "DELETE",
        &format!(
            "/issues/{}/dependencies/blocked_by/{}",
            dependent.number, blocker.id
        ),
        &json!({"dependent_id": dependent.id, "blocker_number": blocker.number}),
        None,
    )
}

fn missing_id(relation: NativeRelation, source: IssueRef, target_id: &TodoId) -> String {
    let label = match relation {
        NativeRelation::Group => "group",
        NativeRelation::Prerequisite => "prerequisite",
    };
    _reflect::request_identity(
        "MISSING",
        &format!("/issues/{}/{label}", source.number),
        &json!({"source_id": source.id, "target_id": target_id.as_str()}),
        None,
    )
}

fn distinct_prerequisites(after: &[TodoRef]) -> Vec<&TodoRef> {
    let mut seen = HashSet::with_capacity(after.len());
    after.iter().filter(|p| seen.insert(p.id.clone())).collect()
}

/// Computes the pure native diff for `record` bound to `source_issue` in
/// `repository` against retained `state` and current project `catalog`.
pub(crate) fn plan_native(
    record: &TodoRecord,
    state: &NativeIssueState,
    repository: &str,
    source_issue: IssueRef,
    catalog: &TargetCatalog,
) -> NativePlan {
    let empty = NativeIssueState::default();
    let eff = if state.is_bound_to(repository, source_issue) {
        state
    } else {
        &empty
    };

    let kind = match eff.kind {
        Some(NativeKindOutcome::Applied { kind } | NativeKindOutcome::Unavailable { kind })
            if kind == record.kind =>
        {
            None
        }
        _ => Some(record.kind),
    };
    let parent = plan_parent(record, eff, source_issue, catalog);
    let desired = distinct_prerequisites(&record.after);

    let mut blocker_detaches = Vec::new();
    for confirmed in &eff.blockers {
        let same = desired.iter().any(|p| p.id == confirmed.target_id)
            && matches!(catalog.state(&confirmed.target_id), TargetState::Bound { issue, .. } if issue == confirmed.issue);
        if !same {
            let id = blocker_detach_id(source_issue, confirmed.issue);
            if !eff.has_refusal(
                (
                    NativeRelation::Prerequisite,
                    NativeLinkOp::Detach,
                    &confirmed.target_id,
                    Some(confirmed.issue),
                ),
                &id,
            ) {
                blocker_detaches.push((
                    confirmed.clone(),
                    catalog
                        .slug_for(&confirmed.target_id, &eff.refusals, &record.slug)
                        .clone(),
                ));
            }
        }
    }

    let mut blocker_attaches = Vec::new();
    let mut blocker_missing = Vec::new();
    for prereq in desired {
        match catalog.state(&prereq.id) {
            TargetState::Bound { issue, verified } => {
                if eff
                    .blockers
                    .iter()
                    .any(|b| b.target_id == prereq.id && b.issue == issue)
                {
                    continue;
                }
                let id = blocker_attach_id(source_issue, issue);
                if !eff.has_refusal(
                    (
                        NativeRelation::Prerequisite,
                        NativeLinkOp::Attach,
                        &prereq.id,
                        Some(issue),
                    ),
                    &id,
                ) {
                    blocker_attaches.push((
                        prereq.id.clone(),
                        catalog.slug_or(&prereq.id, &prereq.slug).clone(),
                        issue,
                        verified,
                    ));
                }
            }
            TargetState::PendingCreation => {}
            TargetState::Unavailable => {
                let id = missing_id(NativeRelation::Prerequisite, source_issue, &prereq.id);
                if !eff.has_refusal(
                    (
                        NativeRelation::Prerequisite,
                        NativeLinkOp::Attach,
                        &prereq.id,
                        None,
                    ),
                    &id,
                ) {
                    blocker_missing.push((
                        prereq.id.clone(),
                        catalog.slug_or(&prereq.id, &prereq.slug).clone(),
                    ));
                }
            }
        }
    }

    NativePlan {
        kind,
        parent,
        uncertain_blockers: eff.uncertain_blockers,
        blocker_detaches,
        blocker_attaches,
        blocker_missing,
    }
}

fn plan_parent(
    record: &TodoRecord,
    eff: &NativeIssueState,
    source_issue: IssueRef,
    catalog: &TargetCatalog,
) -> ParentAction {
    if eff.uncertain_parent {
        return ParentAction::ReconcileUncertain;
    }
    let old_detachable = |skip: Option<&TodoId>| -> Option<(ConfirmedLink, TodoSlug)> {
        let old = eff.parent.as_ref()?;
        if skip == Some(&old.target_id) {
            return None;
        }
        let id = parent_detach_id(old.issue, source_issue);
        if eff.has_refusal(
            (
                NativeRelation::Group,
                NativeLinkOp::Detach,
                &old.target_id,
                Some(old.issue),
            ),
            &id,
        ) {
            return None;
        }
        Some((
            old.clone(),
            catalog
                .slug_for(&old.target_id, &eff.refusals, &record.slug)
                .clone(),
        ))
    };
    let detach_action = |entry: Option<(ConfirmedLink, TodoSlug)>| {
        entry.map_or(ParentAction::None, |(confirmed, target_slug)| {
            ParentAction::Detach {
                confirmed,
                target_slug,
            }
        })
    };

    let Some(group) = &record.group else {
        return detach_action(old_detachable(None));
    };

    let target_slug = catalog.slug_or(&group.id, &group.slug).clone();
    match catalog.state(&group.id) {
        TargetState::Bound { issue, verified } => {
            if eff
                .parent
                .as_ref()
                .is_some_and(|p| p.target_id == group.id && p.issue == issue)
            {
                return ParentAction::None;
            }
            let replace_parent = eff.parent.is_some();
            let id = parent_attach_id(issue, source_issue);
            if eff.has_refusal(
                (
                    NativeRelation::Group,
                    NativeLinkOp::Attach,
                    &group.id,
                    Some(issue),
                ),
                &id,
            ) {
                return detach_action(old_detachable(Some(&group.id)));
            }
            ParentAction::Attach {
                target_id: group.id.clone(),
                target_slug,
                target_issue: issue,
                verified,
                replace_parent,
            }
        }
        TargetState::PendingCreation => ParentAction::None,
        TargetState::Unavailable => {
            let detach_old = old_detachable(None);
            let id = missing_id(NativeRelation::Group, source_issue, &group.id);
            if eff.has_refusal(
                (NativeRelation::Group, NativeLinkOp::Attach, &group.id, None),
                &id,
            ) {
                return detach_action(detach_old);
            }
            ParentAction::RecordMissing {
                target_id: group.id.clone(),
                target_slug,
                detach_old,
            }
        }
    }
}

/// Context passed from `ReflectionSession::flush_pass` into `_reflect::flush`.
pub(crate) struct NativeFlushContext<'a> {
    pub catalog: &'a TargetCatalog,
    pub validated: &'a mut HashMap<u64, EndpointCheck>,
}

/// Executes native Issue Type, sub-issue, and `blocked_by` reconciliation for
/// `record` on `source_issue` using `source_snapshot`. Partial progress stays on
/// `state` even if a later request fails. When a repository is recreated at the
/// same issue number and `source_snapshot` still carries `record.id`'s marker,
/// updates `source_issue` to the live REST `IssueRef`.
pub(crate) fn reconcile_native(
    gh: &GitHub,
    record: &TodoRecord,
    state: &mut NativeIssueState,
    source_issue: &mut IssueRef,
    source_snapshot: &Value,
    catalog: &TargetCatalog,
    validated: &mut HashMap<u64, EndpointCheck>,
) -> Result<(), GitHubError> {
    let recorded_source = *source_issue;
    let source_path = format!("/issues/{}", recorded_source.number);
    let actual_source = _reflect::validated_issue_ref(source_snapshot, &source_path)?;
    if actual_source != recorded_source {
        if actual_source.number == recorded_source.number
            && source_snapshot["body"]
                .as_str()
                .and_then(super::_envelope::issue_identity)
                == Some(record.id.clone())
        {
            tracing::warn!(
                event = "work_issue_id_rebound",
                todo = %record.slug,
                issue = actual_source.number,
                recorded_id = recorded_source.id,
                actual_id = actual_source.id,
                "rebound reflected issue id after repository recreation"
            );
            *source_issue = actual_source;
        } else {
            return Err(GitHubError::Decode {
                path: source_path,
                message: format!(
                    "issue #{} identity {} does not match recorded id {}",
                    recorded_source.number, actual_source.id, recorded_source.id
                ),
            });
        }
    }
    let source_issue = *source_issue;
    validated.insert(source_issue.number, EndpointCheck::Valid(source_issue));

    let repository = gh.repository();
    if !state.is_bound_to(repository, source_issue) {
        *state = NativeIssueState {
            source: Some(BoundSource {
                repository: repository.to_owned(),
                issue: source_issue,
            }),
            ..NativeIssueState::default()
        };
    }

    retire_obsolete_refusals(record, state, catalog);
    let source = SourceRef {
        todo: &record.id,
        issue: source_issue,
    };
    reconcile_kind(gh, source, record.kind, state, source_snapshot)?;
    let mut cached_blockers: Option<BTreeSet<IssueRef>> = None;
    if state.uncertain_parent {
        resolve_uncertain_parent(gh, record, state, source_issue, catalog)?;
    }
    if state.uncertain_blockers {
        resolve_uncertain_blockers(
            gh,
            record,
            state,
            source_issue,
            catalog,
            &mut cached_blockers,
        )?;
    }

    let plan = plan_native(record, state, repository, source_issue, catalog);
    if !plan.has_work() {
        return Ok(());
    }
    reconcile_parent(gh, source, state, plan.parent, validated)?;
    reconcile_blockers(
        gh,
        source,
        state,
        BlockerOps {
            detaches: plan.blocker_detaches,
            attaches: plan.blocker_attaches,
            missing: plan.blocker_missing,
        },
        validated,
        &mut cached_blockers,
    )
}

#[derive(Clone, Copy)]
struct SourceRef<'a> {
    todo: &'a TodoId,
    issue: IssueRef,
}

fn record_link_refusal(
    state: &mut NativeIssueState,
    source: SourceRef<'_>,
    refusal: NativeLinkRefusal,
) {
    if refusal.target_issue.is_none() {
        tracing::warn!(
            event = "work_native_target_missing",
            todo = %source.todo,
            issue = source.issue.number,
            relation = ?refusal.relation,
            op = ?refusal.op,
            target_todo = %refusal.target_id,
            reason = %refusal.detail,
            "native relationship target has no GitHub issue in this repository; retaining per-link refusal"
        );
    } else {
        tracing::warn!(
            event = "work_native_link_refused",
            todo = %source.todo,
            issue = source.issue.number,
            relation = ?refusal.relation,
            op = ?refusal.op,
            target_todo = %refusal.target_id,
            target_issue = refusal.target_issue.map(|i| i.number),
            reason = %refusal.detail,
            "GitHub refused native relationship operation; retaining per-link refusal"
        );
    }
    state.set_refusal(refusal);
}

fn retire_obsolete_refusals(
    record: &TodoRecord,
    state: &mut NativeIssueState,
    catalog: &TargetCatalog,
) {
    let mut kept = Vec::with_capacity(state.refusals.len());
    for mut refusal in std::mem::take(&mut state.refusals) {
        if !state.refusal_applies_to_record(&refusal, record) {
            continue;
        }
        if refusal.op == NativeLinkOp::Attach {
            let fallback_slug = match refusal.relation {
                NativeRelation::Group => record.group.as_ref().map(|g| &g.slug),
                NativeRelation::Prerequisite => record
                    .after
                    .iter()
                    .find(|p| p.id == refusal.target_id)
                    .map(|p| &p.slug),
            };
            if let Some(slug) = fallback_slug {
                refusal.target_slug = catalog.slug_or(&refusal.target_id, slug).clone();
            }
            let binding_matches = match catalog.state(&refusal.target_id) {
                TargetState::Bound { issue, .. } => refusal.target_issue == Some(issue),
                TargetState::Unavailable => refusal.target_issue.is_none(),
                TargetState::PendingCreation => false,
            };
            if !binding_matches {
                continue;
            }
        }
        kept.push(refusal);
    }
    state.refusals = kept;
}

fn reconcile_kind(
    gh: &GitHub,
    source: SourceRef<'_>,
    kind: TodoKind,
    state: &mut NativeIssueState,
    source_snapshot: &Value,
) -> Result<(), GitHubError> {
    let source_issue = source.issue;
    let wanted = github_type_name(kind);
    if source_snapshot["type"]["name"].as_str() == Some(wanted) {
        state.kind = Some(NativeKindOutcome::Applied { kind });
        return Ok(());
    }
    if matches!(
        state.kind,
        Some(NativeKindOutcome::Applied { kind: k } | NativeKindOutcome::Unavailable { kind: k }) if k == kind
    ) {
        return Ok(());
    }
    let path = format!("/issues/{}", source_issue.number);
    match gh.patch(&path, &json!({ "type": wanted })) {
        Ok(resp) => {
            let returned = _reflect::validated_issue_ref(&resp, &path)?;
            if returned != source_issue {
                return Err(GitHubError::Decode {
                    path,
                    message: format!(
                        "type update answer for issue #{} had mismatched id {}",
                        source_issue.number, returned.id
                    ),
                });
            }
            if resp["type"]["name"].as_str() == Some(wanted) {
                state.kind = Some(NativeKindOutcome::Applied { kind });
            } else {
                // GitHub silently omitted the unsupported type on a valid issue.
                tracing::warn!(
                    event = "work_native_type_unavailable",
                    todo = %source.todo,
                    issue = source_issue.number,
                    kind = %kind,
                    reason = "silent_omission",
                    "GitHub omitted unsupported native Issue Type; falling back to kind label"
                );
                if resp["type"]["name"].is_string() {
                    clear_contradicting_type(gh, source, &path)?;
                }
                state.kind = Some(NativeKindOutcome::Unavailable { kind });
            }
            Ok(())
        }
        Err(GitHubError::Invalid { .. }) => {
            // Source issue was verified present above; 400/422 on type-only PATCH settles fallback.
            tracing::warn!(
                event = "work_native_type_unavailable",
                todo = %source.todo,
                issue = source_issue.number,
                kind = %kind,
                reason = "refused",
                "GitHub refused native Issue Type; falling back to kind label"
            );
            if source_snapshot["type"]["name"].is_string() {
                clear_contradicting_type(gh, source, &path)?;
            }
            state.kind = Some(NativeKindOutcome::Unavailable { kind });
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn clear_contradicting_type(
    gh: &GitHub,
    source: SourceRef<'_>,
    path: &str,
) -> Result<(), GitHubError> {
    match gh.patch(path, &json!({ "type": Value::Null })) {
        Ok(resp) => {
            let returned = _reflect::validated_issue_ref(&resp, path)?;
            if returned != source.issue {
                return Err(GitHubError::Decode {
                    path: path.to_owned(),
                    message: format!(
                        "type clear answer for issue #{} had mismatched id {}",
                        source.issue.number, returned.id
                    ),
                });
            }
            Ok(())
        }
        Err(GitHubError::Invalid { .. }) => {
            tracing::warn!(
                event = "work_native_type_clear_refused",
                todo = %source.todo,
                issue = source.issue.number,
                "GitHub refused clearing stale native Issue Type"
            );
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn resolve_uncertain_parent(
    gh: &GitHub,
    record: &TodoRecord,
    state: &mut NativeIssueState,
    source_issue: IssueRef,
    catalog: &TargetCatalog,
) -> Result<(), GitHubError> {
    let path = format!("/issues/{}/parent", source_issue.number);
    match gh.read(&path) {
        Ok(value) => {
            let remote = _reflect::validated_issue_ref(&value, &path)?;
            if let Some(g) = &record.group
                && matches!(catalog.state(&g.id), TargetState::Bound { issue, .. } if issue == remote)
            {
                state.parent = Some(ConfirmedLink {
                    target_id: g.id.clone(),
                    issue: remote,
                });
                state.clear_refusal(NativeRelation::Group, NativeLinkOp::Attach, &g.id);
            } else if !state.parent.as_ref().is_some_and(|p| p.issue == remote) {
                state.parent = None;
            }
            state.uncertain_parent = false;
            Ok(())
        }
        Err(GitHubError::NotFound { .. }) => {
            // `source_snapshot` already proved the child exists, so 404 proves absence.
            state.parent = None;
            state.uncertain_parent = false;
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn resolve_uncertain_blockers(
    gh: &GitHub,
    record: &TodoRecord,
    state: &mut NativeIssueState,
    source_issue: IssueRef,
    catalog: &TargetCatalog,
    cached_blockers: &mut Option<BTreeSet<IssueRef>>,
) -> Result<(), GitHubError> {
    let remote = cached_blocker_refs(gh, source_issue, cached_blockers)?;
    state.blockers.retain(|b| remote.contains(&b.issue));
    for prereq in distinct_prerequisites(&record.after) {
        if let TargetState::Bound { issue, .. } = catalog.state(&prereq.id)
            && remote.contains(&issue)
        {
            state.confirm_blocker(prereq.id.clone(), issue);
        }
    }
    state.uncertain_blockers = false;
    Ok(())
}

fn cached_blocker_refs<'a>(
    gh: &GitHub,
    source_issue: IssueRef,
    cache: &'a mut Option<BTreeSet<IssueRef>>,
) -> Result<&'a BTreeSet<IssueRef>, GitHubError> {
    match cache {
        Some(set) => Ok(set),
        None => Ok(cache.insert(list_blocker_refs(gh, source_issue)?)),
    }
}

fn list_blocker_refs(
    gh: &GitHub,
    source_issue: IssueRef,
) -> Result<BTreeSet<IssueRef>, GitHubError> {
    let path = format!("/issues/{}/dependencies/blocked_by", source_issue.number);
    Ok(gh
        .list(&path)?
        .into_iter()
        .filter_map(|item| _reflect::validated_issue_ref(&item, &path).ok())
        .collect())
}

fn validate_endpoint(
    gh: &GitHub,
    source: SourceRef<'_>,
    expected: IssueRef,
    already_verified: bool,
    validated: &mut HashMap<u64, EndpointCheck>,
) -> Result<EndpointCheck, GitHubError> {
    if already_verified {
        return Ok(EndpointCheck::Valid(expected));
    }
    let log_rejected = |reason: &str| {
        tracing::warn!(
            event = "work_native_endpoint_rejected",
            todo = %source.todo,
            issue = source.issue.number,
            target_issue = expected.number,
            reason,
            "rejecting native relationship write against invalid GitHub endpoint"
        );
    };
    let mismatch = || {
        format!(
            "issue #{} does not match recorded issue identity in this repository",
            expected.number
        )
    };
    if let Some(cached) = validated.get(&expected.number) {
        return Ok(match cached {
            EndpointCheck::Valid(found) if *found == expected => EndpointCheck::Valid(expected),
            EndpointCheck::Valid(_) => {
                log_rejected("identity_mismatch");
                EndpointCheck::WrongObject(mismatch())
            }
            EndpointCheck::NotFound(r) => {
                log_rejected("not_found");
                EndpointCheck::NotFound(r.clone())
            }
            EndpointCheck::WrongObject(r) => {
                log_rejected("wrong_object");
                EndpointCheck::WrongObject(r.clone())
            }
        });
    }
    let path = format!("/issues/{}", expected.number);
    match gh.read(&path) {
        Ok(value) => {
            if value.get("pull_request").is_some_and(|pr| !pr.is_null()) {
                let reason = format!("issue #{} is a pull request, not an issue", expected.number);
                log_rejected("pull_request");
                validated.insert(expected.number, EndpointCheck::WrongObject(reason.clone()));
                return Ok(EndpointCheck::WrongObject(reason));
            }
            let actual = _reflect::issue_ref(&value, &path)?;
            validated.insert(expected.number, EndpointCheck::Valid(actual));
            Ok(if actual == expected {
                EndpointCheck::Valid(actual)
            } else {
                log_rejected("identity_mismatch");
                EndpointCheck::WrongObject(mismatch())
            })
        }
        Err(GitHubError::NotFound { .. }) => {
            let reason = format!(
                "issue #{} was not found in this repository",
                expected.number
            );
            log_rejected("not_found");
            validated.insert(expected.number, EndpointCheck::NotFound(reason.clone()));
            Ok(EndpointCheck::NotFound(reason))
        }
        Err(GitHubError::Status { status: 410, .. }) => {
            let reason = format!(
                "issue #{} was deleted from this repository",
                expected.number
            );
            log_rejected("gone");
            validated.insert(expected.number, EndpointCheck::NotFound(reason.clone()));
            Ok(EndpointCheck::NotFound(reason))
        }
        Err(err) => Err(err),
    }
}

struct ParentRefusal {
    target_id: TodoId,
    target_slug: TodoSlug,
    target_issue: IssueRef,
    identity: String,
    detail: String,
}

fn reconcile_parent(
    gh: &GitHub,
    source: SourceRef<'_>,
    state: &mut NativeIssueState,
    action: ParentAction,
    validated: &mut HashMap<u64, EndpointCheck>,
) -> Result<(), GitHubError> {
    let source_issue = source.issue;
    match action {
        ParentAction::None | ParentAction::ReconcileUncertain => Ok(()),
        ParentAction::Detach {
            confirmed,
            target_slug,
        } => detach_parent(gh, source, state, &confirmed, &target_slug, validated),
        ParentAction::RecordMissing {
            target_id,
            target_slug,
            detach_old,
        } => {
            if let Some((old, old_slug)) = detach_old {
                detach_parent(gh, source, state, &old, &old_slug, validated)?;
            }
            let identity = missing_id(NativeRelation::Group, source_issue, &target_id);
            record_link_refusal(
                state,
                source,
                NativeLinkRefusal {
                    relation: NativeRelation::Group,
                    op: NativeLinkOp::Attach,
                    target_id,
                    target_slug,
                    target_issue: None,
                    identity,
                    detail: MISSING_TARGET_DETAIL.to_owned(),
                },
            );
            Ok(())
        }
        ParentAction::Attach {
            target_id,
            target_slug,
            target_issue,
            verified,
            replace_parent,
        } => {
            let identity = parent_attach_id(target_issue, source_issue);
            match validate_endpoint(gh, source, target_issue, verified, validated)? {
                EndpointCheck::Valid(_) => {}
                EndpointCheck::NotFound(detail) | EndpointCheck::WrongObject(detail) => {
                    return record_parent_attach_refusal(
                        gh,
                        source,
                        state,
                        ParentRefusal {
                            target_id,
                            target_slug,
                            target_issue,
                            identity,
                            detail,
                        },
                        validated,
                    );
                }
            }
            let path = format!("/issues/{}/sub_issues", target_issue.number);
            let body = if replace_parent {
                json!({"sub_issue_id": source_issue.id, "replace_parent": true})
            } else {
                json!({"sub_issue_id": source_issue.id})
            };
            match gh.post(&path, &body) {
                Ok(_) => {
                    state.confirm_parent(target_id, target_issue);
                    Ok(())
                }
                Err(GitHubError::Invalid { .. })
                    if parent_is_already(gh, source_issue, target_issue)? =>
                {
                    state.confirm_parent(target_id, target_issue);
                    Ok(())
                }
                Err(err) if is_definitive_link_refusal(&err) => record_parent_attach_refusal(
                    gh,
                    source,
                    state,
                    ParentRefusal {
                        target_id,
                        target_slug,
                        target_issue,
                        identity,
                        detail: safe_refusal_detail(&err),
                    },
                    validated,
                ),
                Err(err) => {
                    if err.write_outcome_unknown() {
                        state.uncertain_parent = true;
                    }
                    Err(err)
                }
            }
        }
    }
}

fn record_parent_attach_refusal(
    gh: &GitHub,
    source: SourceRef<'_>,
    state: &mut NativeIssueState,
    refusal: ParentRefusal,
    validated: &mut HashMap<u64, EndpointCheck>,
) -> Result<(), GitHubError> {
    if let Some(old) = state
        .parent
        .as_ref()
        .filter(|p| p.target_id != refusal.target_id)
        .cloned()
    {
        let old_slug = state
            .refusals
            .iter()
            .find(|r| r.target_id == old.target_id)
            .map_or_else(|| refusal.target_slug.clone(), |r| r.target_slug.clone());
        detach_parent(gh, source, state, &old, &old_slug, validated)?;
    }
    record_link_refusal(
        state,
        source,
        NativeLinkRefusal {
            relation: NativeRelation::Group,
            op: NativeLinkOp::Attach,
            target_id: refusal.target_id,
            target_slug: refusal.target_slug,
            target_issue: Some(refusal.target_issue),
            identity: refusal.identity,
            detail: refusal.detail,
        },
    );
    Ok(())
}

fn parent_is_already(
    gh: &GitHub,
    source_issue: IssueRef,
    expected: IssueRef,
) -> Result<bool, GitHubError> {
    let path = format!("/issues/{}/parent", source_issue.number);
    match gh.read(&path) {
        Ok(value) => Ok(_reflect::validated_issue_ref(&value, &path)? == expected),
        Err(GitHubError::NotFound { .. } | GitHubError::Status { status: 410, .. }) => Ok(false),
        Err(err) => Err(err),
    }
}

fn detach_parent(
    gh: &GitHub,
    source: SourceRef<'_>,
    state: &mut NativeIssueState,
    confirmed: &ConfirmedLink,
    target_slug: &TodoSlug,
    validated: &mut HashMap<u64, EndpointCheck>,
) -> Result<(), GitHubError> {
    let source_issue = source.issue;
    let identity = parent_detach_id(confirmed.issue, source_issue);
    let keep_refusal = |state: &mut NativeIssueState, detail: String| {
        record_link_refusal(
            state,
            source,
            NativeLinkRefusal {
                relation: NativeRelation::Group,
                op: NativeLinkOp::Detach,
                target_id: confirmed.target_id.clone(),
                target_slug: target_slug.clone(),
                target_issue: Some(confirmed.issue),
                identity: identity.clone(),
                detail,
            },
        );
    };
    let settle_missing =
        |state: &mut NativeIssueState, reason: String| -> Result<(), GitHubError> {
            if !parent_is_already(gh, source_issue, confirmed.issue)? {
                state.clear_parent(&confirmed.target_id);
            } else {
                keep_refusal(state, reason);
            }
            Ok(())
        };
    match validate_endpoint(gh, source, confirmed.issue, false, validated)? {
        EndpointCheck::Valid(_) => {}
        EndpointCheck::WrongObject(reason) => {
            // Never detach from an old parent number now identifying another object.
            keep_refusal(state, reason);
            return Ok(());
        }
        EndpointCheck::NotFound(reason) => return settle_missing(state, reason),
    }
    let path = format!("/issues/{}/sub_issue", confirmed.issue.number);
    match gh.delete(&path, Some(&json!({"sub_issue_id": source_issue.id}))) {
        Ok(_) => {
            state.clear_parent(&confirmed.target_id);
            Ok(())
        }
        Err(GitHubError::NotFound { .. } | GitHubError::Status { status: 410, .. }) => {
            settle_missing(
                state,
                "parent sub-issue link was not found for removal".to_owned(),
            )
        }
        Err(err) if is_definitive_link_refusal(&err) => {
            keep_refusal(state, safe_refusal_detail(&err));
            Ok(())
        }
        Err(err) => {
            if err.write_outcome_unknown() {
                state.uncertain_parent = true;
            }
            Err(err)
        }
    }
}

struct BlockerOps {
    detaches: Vec<(ConfirmedLink, TodoSlug)>,
    attaches: Vec<(TodoId, TodoSlug, IssueRef, bool)>,
    missing: Vec<(TodoId, TodoSlug)>,
}

fn reconcile_blockers(
    gh: &GitHub,
    source: SourceRef<'_>,
    state: &mut NativeIssueState,
    ops: BlockerOps,
    validated: &mut HashMap<u64, EndpointCheck>,
    cached_blockers: &mut Option<BTreeSet<IssueRef>>,
) -> Result<(), GitHubError> {
    let source_issue = source.issue;
    // Remove dropped managed blockers before adding replacements.
    for (confirmed, target_slug) in ops.detaches {
        let identity = blocker_detach_id(source_issue, confirmed.issue);
        let path = format!(
            "/issues/{}/dependencies/blocked_by/{}",
            source_issue.number, confirmed.issue.id
        );
        match gh.delete(&path, None) {
            Ok(_) => {
                state.clear_blocker(&confirmed);
                if let Some(set) = cached_blockers.as_mut() {
                    set.remove(&confirmed.issue);
                }
            }
            Err(GitHubError::NotFound { .. } | GitHubError::Status { status: 410, .. })
                if !cached_blocker_refs(gh, source_issue, cached_blockers)?
                    .contains(&confirmed.issue) =>
            {
                state.clear_blocker(&confirmed);
            }
            Err(err) if is_definitive_link_refusal(&err) => {
                record_link_refusal(
                    state,
                    source,
                    NativeLinkRefusal {
                        relation: NativeRelation::Prerequisite,
                        op: NativeLinkOp::Detach,
                        target_id: confirmed.target_id,
                        target_slug,
                        target_issue: Some(confirmed.issue),
                        identity,
                        detail: safe_refusal_detail(&err),
                    },
                );
            }
            Err(err) => {
                if err.write_outcome_unknown() {
                    state.uncertain_blockers = true;
                }
                return Err(err);
            }
        }
    }

    for (target_id, target_slug, target_issue, verified) in ops.attaches {
        let identity = blocker_attach_id(source_issue, target_issue);
        match validate_endpoint(gh, source, target_issue, verified, validated)? {
            EndpointCheck::Valid(_) => {}
            EndpointCheck::NotFound(detail) | EndpointCheck::WrongObject(detail) => {
                record_link_refusal(
                    state,
                    source,
                    NativeLinkRefusal {
                        relation: NativeRelation::Prerequisite,
                        op: NativeLinkOp::Attach,
                        target_id,
                        target_slug,
                        target_issue: Some(target_issue),
                        identity,
                        detail,
                    },
                );
                continue;
            }
        }
        let path = format!("/issues/{}/dependencies/blocked_by", source_issue.number);
        match gh.post(&path, &json!({"issue_id": target_issue.id})) {
            Ok(_) => {
                state.confirm_blocker(target_id, target_issue);
                if let Some(set) = cached_blockers.as_mut() {
                    set.insert(target_issue);
                }
            }
            Err(GitHubError::Invalid { .. })
                if cached_blocker_refs(gh, source_issue, cached_blockers)?
                    .contains(&target_issue) =>
            {
                state.confirm_blocker(target_id, target_issue);
            }
            Err(err) if is_definitive_link_refusal(&err) => {
                record_link_refusal(
                    state,
                    source,
                    NativeLinkRefusal {
                        relation: NativeRelation::Prerequisite,
                        op: NativeLinkOp::Attach,
                        target_id,
                        target_slug,
                        target_issue: Some(target_issue),
                        identity,
                        detail: safe_refusal_detail(&err),
                    },
                );
            }
            Err(err) => {
                if err.write_outcome_unknown() {
                    state.uncertain_blockers = true;
                }
                return Err(err);
            }
        }
    }

    for (target_id, target_slug) in ops.missing {
        let identity = missing_id(NativeRelation::Prerequisite, source_issue, &target_id);
        record_link_refusal(
            state,
            source,
            NativeLinkRefusal {
                relation: NativeRelation::Prerequisite,
                op: NativeLinkOp::Attach,
                target_id,
                target_slug,
                target_issue: None,
                identity,
                detail: MISSING_TARGET_DETAIL.to_owned(),
            },
        );
    }
    Ok(())
}

fn is_definitive_link_refusal(err: &GitHubError) -> bool {
    matches!(
        err,
        GitHubError::Invalid { .. }
            | GitHubError::NotFound { .. }
            | GitHubError::Status {
                status: 403 | 405 | 410,
                ..
            }
    )
}

fn safe_refusal_detail(err: &GitHubError) -> String {
    match err {
        GitHubError::Invalid { detail, .. } => detail.clone(),
        GitHubError::NotFound { .. } => {
            "target issue or endpoint was not found in this repository".to_owned()
        }
        GitHubError::Status {
            status, message, ..
        } => {
            if message.is_empty() {
                format!("HTTP {status}")
            } else {
                format!("HTTP {status}: {message}")
            }
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{Actor, TodoStatus};
    use crate::work::_model::{SCHEMA, TodoRef};
    use crate::work::_session::{ReflectionStatus, status_of};
    use crate::work::_store::{LocalItem, ReflectionState};
    use instrukt_core::ids::ProjectSlug;
    use instrukt_runner::interfaces::CatchUp;

    fn todo_id(byte: &str) -> TodoId {
        TodoId::parse(&byte.repeat(16)).unwrap()
    }

    fn set_entry(catalog: &mut TargetCatalog, id: &TodoId, slug: &TodoSlug, state: TargetState) {
        catalog.entries.insert(
            id.clone(),
            TargetEntry {
                state,
                slug: slug.clone(),
            },
        );
    }

    fn sample_item(id: &str, slug: &str, kind: TodoKind) -> LocalItem {
        LocalItem {
            record: TodoRecord {
                schema: SCHEMA,
                id: todo_id(id),
                project: ProjectSlug::parse("demo").unwrap(),
                slug: TodoSlug::parse(slug).unwrap(),
                prior_slugs: Vec::new(),
                kind,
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
                adopted_contribution: None,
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
        let mut item = sample_item("11", "item", TodoKind::Change);
        item.reflection.native_issue.kind = Some(NativeKindOutcome::Unavailable {
            kind: TodoKind::Change,
        });
        assert_eq!(status_of(&item), ReflectionStatus::Reflected);

        let missing = todo_id("22");
        let missing_slug = TodoSlug::parse("missing-prereq").unwrap();
        item.record.after.push(TodoRef {
            id: missing.clone(),
            slug: missing_slug.clone(),
        });
        item.reflection
            .native_issue
            .refusals
            .push(NativeLinkRefusal {
                relation: NativeRelation::Prerequisite,
                op: NativeLinkOp::Attach,
                target_id: missing,
                target_slug: missing_slug,
                target_issue: None,
                identity: "sha256:missing".into(),
                detail: MISSING_TARGET_DETAIL.into(),
            });
        insta::assert_debug_snapshot!(
            status_of(&item),
            @r#"
        Pending(
            Failed(
                "cannot reflect prerequisite link to `missing-prereq`: target has no GitHub issue in this repository",
            ),
        )
        "#
        );

        item.record.after.clear();
        assert_eq!(status_of(&item), ReflectionStatus::Reflected);
    }

    #[test]
    fn pure_diff_detects_target_rebind_without_source_revision_change() {
        let repo = "acme/demo";
        let source_issue = IssueRef {
            number: 10,
            id: 1000,
        };
        let parent_id = todo_id("22");
        let parent_slug = TodoSlug::parse("parent").unwrap();
        let old_issue = IssueRef {
            number: 5,
            id: 5000,
        };
        let new_issue = IssueRef {
            number: 5,
            id: 5001,
        };

        let mut child = sample_item("11", "child", TodoKind::Change);
        child.record.group = Some(TodoRef {
            id: parent_id.clone(),
            slug: parent_slug.clone(),
        });
        child.reflection.native_issue = NativeIssueState {
            source: Some(BoundSource {
                repository: repo.into(),
                issue: source_issue,
            }),
            kind: Some(NativeKindOutcome::Applied {
                kind: TodoKind::Change,
            }),
            parent: Some(ConfirmedLink {
                target_id: parent_id.clone(),
                issue: old_issue,
            }),
            ..NativeIssueState::default()
        };

        let mut catalog = TargetCatalog::default();
        set_entry(
            &mut catalog,
            &parent_id,
            &parent_slug,
            TargetState::Bound {
                issue: old_issue,
                verified: true,
            },
        );
        assert!(
            !plan_native(
                &child.record,
                &child.reflection.native_issue,
                repo,
                source_issue,
                &catalog
            )
            .has_work()
        );

        // Same issue number, different REST id: reopens attach with replace_parent.
        set_entry(
            &mut catalog,
            &parent_id,
            &parent_slug,
            TargetState::Bound {
                issue: new_issue,
                verified: true,
            },
        );
        let rebound = plan_native(
            &child.record,
            &child.reflection.native_issue,
            repo,
            source_issue,
            &catalog,
        );
        assert_eq!(
            rebound.parent,
            ParentAction::Attach {
                target_id: parent_id,
                target_slug: parent_slug,
                target_issue: new_issue,
                verified: true,
                replace_parent: true,
            }
        );
    }

    #[test]
    fn pure_diff_suppresses_unchanged_refusal_and_reopens_on_changed_binding() {
        let repo = "acme/demo";
        let source_issue = IssueRef {
            number: 10,
            id: 1000,
        };
        let dep_id = todo_id("33");
        let dep_slug = TodoSlug::parse("dep").unwrap();
        let v1 = IssueRef {
            number: 3,
            id: 3000,
        };
        let v2 = IssueRef {
            number: 4,
            id: 4000,
        };

        let mut item = sample_item("11", "item", TodoKind::Change);
        item.record.after.push(TodoRef {
            id: dep_id.clone(),
            slug: dep_slug.clone(),
        });
        item.reflection.native_issue = NativeIssueState {
            source: Some(BoundSource {
                repository: repo.into(),
                issue: source_issue,
            }),
            kind: Some(NativeKindOutcome::Applied {
                kind: TodoKind::Change,
            }),
            refusals: vec![NativeLinkRefusal {
                relation: NativeRelation::Prerequisite,
                op: NativeLinkOp::Attach,
                target_id: dep_id.clone(),
                target_slug: dep_slug.clone(),
                target_issue: Some(v1),
                identity: blocker_attach_id(source_issue, v1),
                detail: "blocked_by refused".into(),
            }],
            ..NativeIssueState::default()
        };

        let mut catalog = TargetCatalog::default();
        set_entry(
            &mut catalog,
            &dep_id,
            &dep_slug,
            TargetState::Bound {
                issue: v1,
                verified: true,
            },
        );
        assert!(
            !plan_native(
                &item.record,
                &item.reflection.native_issue,
                repo,
                source_issue,
                &catalog
            )
            .has_work()
        );

        set_entry(
            &mut catalog,
            &dep_id,
            &dep_slug,
            TargetState::Bound {
                issue: v2,
                verified: true,
            },
        );
        let plan = plan_native(
            &item.record,
            &item.reflection.native_issue,
            repo,
            source_issue,
            &catalog,
        );
        assert_eq!(plan.blocker_attaches, vec![(dep_id, dep_slug, v2, true)]);
    }

    #[test]
    fn pure_diff_detaches_stale_blockers_and_waits_locally_on_pending_target() {
        let repo = "acme/demo";
        let source_issue = IssueRef {
            number: 10,
            id: 1000,
        };
        let old_dep = todo_id("44");
        let pending_dep = todo_id("55");
        let old_issue = IssueRef {
            number: 8,
            id: 8000,
        };

        let mut item = sample_item("11", "item", TodoKind::Change);
        item.record.after.push(TodoRef {
            id: pending_dep.clone(),
            slug: TodoSlug::parse("pending-dep").unwrap(),
        });
        item.reflection.native_issue = NativeIssueState {
            source: Some(BoundSource {
                repository: repo.into(),
                issue: source_issue,
            }),
            kind: Some(NativeKindOutcome::Applied {
                kind: TodoKind::Change,
            }),
            blockers: vec![ConfirmedLink {
                target_id: old_dep.clone(),
                issue: old_issue,
            }],
            ..NativeIssueState::default()
        };

        let mut catalog = TargetCatalog::default();
        set_entry(
            &mut catalog,
            &old_dep,
            &TodoSlug::parse("old-dep").unwrap(),
            TargetState::Bound {
                issue: old_issue,
                verified: true,
            },
        );
        set_entry(
            &mut catalog,
            &pending_dep,
            &TodoSlug::parse("pending-dep").unwrap(),
            TargetState::PendingCreation,
        );

        let plan = plan_native(
            &item.record,
            &item.reflection.native_issue,
            repo,
            source_issue,
            &catalog,
        );
        assert_eq!(
            plan.blocker_detaches,
            vec![(
                ConfirmedLink {
                    target_id: old_dep,
                    issue: old_issue
                },
                TodoSlug::parse("old-dep").unwrap()
            )]
        );
        assert!(plan.blocker_attaches.is_empty());
        assert!(plan.blocker_missing.is_empty());
    }
}
