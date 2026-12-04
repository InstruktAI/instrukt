//! One complete-loss-set decision. No owner query or native effect lives here.
use crate::{
    history::{Capture, CoveredCapture},
    interfaces::{BehavioralCompletion, ExecutionCoverage, Membership},
    runtime::purge::{ConversationProvenance, LossKind, LossSet, ParentDependency},
};
use instrukt_core::ids::{ProjectSlug, SessionRef};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) const MAX_LOSS_MEMBERS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deferral {
    Off,
    InventoryUnavailable,
    OutsideInventory,
    ProjectChanged,
    ProtectionUnavailable,
    Protected,
    Unfinished,
    RecentActivity,
    NotQuiet,
    Pinned,
    ParentDependency,
    UnknownProvenance,
    MembershipUnavailable,
    CaptureAbsent,
    CaptureIncomplete,
    CaptureStale,
    CaptureDisabled,
    CaptureFailed,
    ExtractionPending,
    ExtractionUnavailable,
    ExtractionDisabled,
    ExtractionUnsupported,
    ExtractionFailed,
    ExtractionStale,
    Changed,
    OutstandingLimit,
    WorkBudget,
    Unavailable,
}

pub(super) struct DialogueEvidence {
    pub membership: Membership,
    pub capture: Capture,
    pub selection: crate::history::SelectionRevision,
}

pub(super) struct Evidence<'a> {
    pub home: &'a Path,
    pub loss: &'a LossSet,
    pub inventory: &'a BTreeMap<SessionRef, ProjectSlug>,
    pub protected: &'a BTreeSet<SessionRef>,
    pub dialogue: &'a BTreeMap<SessionRef, DialogueEvidence>,
    pub extraction: &'a BehavioralCompletion,
    pub cutoff: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Release {
    pub captures: BTreeMap<SessionRef, CoveredCapture>,
    pub extraction: BehavioralCompletion,
}

pub(super) fn coverage(home: &Path, loss: &LossSet) -> ExecutionCoverage {
    ExecutionCoverage {
        home: home.into(),
        source: loss.source.clone(),
        incarnation: loss.incarnation.clone(),
        members: loss
            .members
            .iter()
            .map(|member| (member.session.clone(), member.execution.clone()))
            .collect(),
    }
}

pub(super) fn eligible(evidence: &Evidence<'_>) -> Result<Release, Deferral> {
    let Evidence {
        home,
        loss,
        inventory,
        protected,
        dialogue,
        extraction,
        cutoff,
    } = evidence;
    if loss.members.is_empty() || loss.members.len() > MAX_LOSS_MEMBERS {
        return Err(Deferral::WorkBudget);
    }
    if loss
        .members
        .iter()
        .filter(|member| member.session == loss.root && member.kind == LossKind::ThreadDeletion)
        .count()
        != 1
    {
        return Err(Deferral::OutsideInventory);
    }
    if coverage(home, loss).members.len() != loss.members.len() {
        return Err(Deferral::OutsideInventory);
    }
    let project = inventory
        .get(&loss.root)
        .ok_or(Deferral::OutsideInventory)?;
    let native_project = loss
        .members
        .iter()
        .find(|member| member.session == loss.root)
        .and_then(|member| member.project_id.as_deref())
        .ok_or(Deferral::ProjectChanged)?;
    let mut captures = BTreeMap::new();
    for member in &loss.members {
        if member.session.runtime != loss.root.runtime {
            return Err(Deferral::OutsideInventory);
        }
        if inventory.get(&member.session) != Some(project) {
            return Err(Deferral::OutsideInventory);
        }
        if member.project_id.as_deref() != Some(native_project) {
            return Err(Deferral::ProjectChanged);
        }
        if protected.contains(&member.session) {
            return Err(Deferral::Protected);
        }
        if member.pinned != Some(false) {
            return Err(Deferral::Pinned);
        }
        if member.quiet != Some(true) {
            return Err(Deferral::NotQuiet);
        }
        if member.parent_dependency != ParentDependency::Independent {
            return Err(Deferral::ParentDependency);
        }
        if !member.finished_at.is_some_and(|at| at <= *cutoff) {
            return Err(Deferral::Unfinished);
        }
        if !member.latest_activity.is_some_and(|at| at <= *cutoff) {
            return Err(Deferral::RecentActivity);
        }
        let facts = dialogue
            .get(&member.session)
            .ok_or(Deferral::MembershipUnavailable)?;
        let human = match (member.provenance, facts.membership) {
            (ConversationProvenance::HumanParticipation, _) | (_, Membership::Confirmed) => true,
            (ConversationProvenance::AutomationOnly, Membership::NotMember) => false,
            (ConversationProvenance::AutomationOnly, Membership::Unavailable) => {
                return Err(Deferral::MembershipUnavailable);
            }
            (ConversationProvenance::Unknown, _) => return Err(Deferral::UnknownProvenance),
        };
        if human {
            let expected = member
                .dialogue
                .as_ref()
                .ok_or(Deferral::CaptureIncomplete)?;
            if expected.incarnation != loss.incarnation
                || expected.conversation != member.session.id
            {
                return Err(Deferral::CaptureStale);
            }
            match &facts.capture {
                Capture::Current { covered }
                    if covered.dialogue == *expected && covered.selection == facts.selection =>
                {
                    captures.insert(member.session.clone(), covered.clone());
                }
                Capture::Current { .. } | Capture::Stale => return Err(Deferral::CaptureStale),
                Capture::Absent => return Err(Deferral::CaptureAbsent),
                Capture::Incomplete => return Err(Deferral::CaptureIncomplete),
                Capture::Disabled => return Err(Deferral::CaptureDisabled),
                Capture::Failed { .. } => return Err(Deferral::CaptureFailed),
            }
        }
    }
    match extraction {
        BehavioralCompletion::Completed {
            coverage: completed,
            reference,
            ..
        } if *completed == coverage(home, loss) && !reference.trim().is_empty() => {}
        BehavioralCompletion::Completed { .. } => return Err(Deferral::ExtractionStale),
        BehavioralCompletion::Pending => return Err(Deferral::ExtractionPending),
        BehavioralCompletion::Unavailable => return Err(Deferral::ExtractionUnavailable),
        BehavioralCompletion::Disabled => return Err(Deferral::ExtractionDisabled),
        BehavioralCompletion::Unsupported => return Err(Deferral::ExtractionUnsupported),
        BehavioralCompletion::Failed { .. } => return Err(Deferral::ExtractionFailed),
    }
    Ok(Release {
        captures,
        extraction: (*extraction).clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        history::SelectionRevision,
        interfaces::{ExtractionFacts, MembershipRevision},
        runtime::{
            cold_text::{CompleteDialogue, DialogueRevision, SourceIncarnation},
            purge::{ExecutionRevision, LossMember, RealizationId},
        },
    };
    use std::path::PathBuf;

    struct Facts {
        home: PathBuf,
        loss: LossSet,
        inventory: BTreeMap<SessionRef, ProjectSlug>,
        protected: BTreeSet<SessionRef>,
        dialogue: BTreeMap<SessionRef, DialogueEvidence>,
        extraction: BehavioralCompletion,
        cutoff: Timestamp,
    }
    impl Facts {
        fn eligible(&self) -> Result<Release, Deferral> {
            eligible(&Evidence {
                home: &self.home,
                loss: &self.loss,
                inventory: &self.inventory,
                protected: &self.protected,
                dialogue: &self.dialogue,
                extraction: &self.extraction,
                cutoff: self.cutoff,
            })
        }
        fn session(&self, index: usize) -> SessionRef {
            self.loss.members[index].session.clone()
        }
        fn complete(&mut self) {
            self.extraction = BehavioralCompletion::Completed {
                coverage: coverage(&self.home, &self.loss),
                reference: "owner-receipt".into(),
                facts: ExtractionFacts::ExaminedEmpty,
            };
        }
    }
    fn baseline() -> Facts {
        let incarnation = SourceIncarnation::new("source-generation".into());
        let selection =
            SelectionRevision::current(&MembershipRevision::new("known-membership".into()));
        let old: Timestamp = "2026-06-01T00:00:00Z".parse().unwrap();
        let mut members = Vec::new();
        let mut dialogue = BTreeMap::new();
        let mut inventory = BTreeMap::new();
        for (id, kind, provenance) in [
            (
                "root",
                LossKind::ThreadDeletion,
                ConversationProvenance::HumanParticipation,
            ),
            (
                "side-chat",
                LossKind::ThreadDeletion,
                ConversationProvenance::AutomationOnly,
            ),
            (
                "deleted-source",
                LossKind::ReleasedContent,
                ConversationProvenance::HumanParticipation,
            ),
        ] {
            let session = SessionRef::parse(&format!("t3:{id}")).unwrap();
            let complete = CompleteDialogue {
                incarnation: incarnation.clone(),
                conversation: session.id.clone(),
                revision: DialogueRevision::new(format!("dialogue-{id}")),
            };
            let capture = if provenance == ConversationProvenance::HumanParticipation {
                Capture::Current {
                    covered: CoveredCapture {
                        dialogue: complete.clone(),
                        selection: selection.clone(),
                    },
                }
            } else {
                Capture::Absent
            };
            dialogue.insert(
                session.clone(),
                DialogueEvidence {
                    membership: Membership::NotMember,
                    capture,
                    selection: selection.clone(),
                },
            );
            inventory.insert(session.clone(), ProjectSlug::parse("demo").unwrap());
            members.push(LossMember {
                session,
                project_id: Some("native-project".into()),
                kind,
                finished_at: Some(old),
                latest_activity: Some(old),
                quiet: Some(true),
                pinned: Some(false),
                parent_dependency: ParentDependency::Independent,
                provenance,
                dialogue: Some(complete),
                execution: ExecutionRevision::new(format!("execution-{id}")),
            });
        }
        let root = members[0].session.clone();
        let loss = LossSet {
            root,
            source: "t3:source".into(),
            incarnation,
            realization: RealizationId::new("evaluated-realization".into()),
            members,
        };
        let mut facts = Facts {
            home: "/test/home".into(),
            loss,
            inventory,
            protected: BTreeSet::new(),
            dialogue,
            extraction: BehavioralCompletion::Unavailable,
            cutoff: "2026-09-02T00:00:00Z".parse().unwrap(),
        };
        facts.complete();
        facts
    }

    #[test]
    fn matching_examined_empty_completion_releases_the_complete_loss_set() {
        let facts = baseline();
        let release = facts.eligible().unwrap();
        assert_eq!(
            release.captures.keys().cloned().collect::<Vec<_>>(),
            vec![facts.session(2), facts.session(0)]
        );
        assert_eq!(release.extraction, facts.extraction);
    }
    #[test]
    fn protection_of_a_side_chat_or_released_source_keeps_the_entire_operation() {
        for index in [0, 1, 2] {
            let mut facts = baseline();
            facts.protected.insert(facts.session(index));
            assert_eq!(facts.eligible().unwrap_err(), Deferral::Protected);
        }
    }
    #[test]
    fn every_member_needs_known_unpinned_and_quiet_state() {
        for pinned in [None, Some(true)] {
            let mut facts = baseline();
            facts.loss.members[2].pinned = pinned;
            assert_eq!(facts.eligible().unwrap_err(), Deferral::Pinned);
        }
        for quiet in [None, Some(false)] {
            let mut facts = baseline();
            facts.loss.members[1].quiet = quiet;
            assert_eq!(facts.eligible().unwrap_err(), Deferral::NotQuiet);
        }
    }
    #[test]
    fn both_finish_and_activity_use_the_same_inclusive_cutoff() {
        let mut facts = baseline();
        facts.loss.members[1].finished_at = Some(facts.cutoff);
        facts.loss.members[1].latest_activity = Some(facts.cutoff);
        assert!(facts.eligible().is_ok());
        facts.loss.members[1].latest_activity = Some(
            facts
                .cutoff
                .checked_add(jiff::SignedDuration::from_nanos(1))
                .unwrap(),
        );
        assert_eq!(facts.eligible().unwrap_err(), Deferral::RecentActivity);
        facts.loss.members[1].latest_activity = Some(facts.cutoff);
        facts.loss.members[1].finished_at = None;
        assert_eq!(facts.eligible().unwrap_err(), Deferral::Unfinished);
    }
    #[test]
    fn live_or_unestablished_parent_dependency_defers_automation() {
        for dependency in [ParentDependency::Required, ParentDependency::Unknown] {
            let mut facts = baseline();
            facts.loss.members[1].parent_dependency = dependency;
            assert_eq!(facts.eligible().unwrap_err(), Deferral::ParentDependency);
        }
    }
    #[test]
    fn every_loss_member_must_belong_to_the_admitted_project() {
        let mut facts = baseline();
        facts.inventory.remove(&facts.session(2));
        assert_eq!(facts.eligible().unwrap_err(), Deferral::OutsideInventory);
        facts
            .inventory
            .insert(facts.session(2), ProjectSlug::parse("another").unwrap());
        assert_eq!(facts.eligible().unwrap_err(), Deferral::OutsideInventory);
    }
    #[test]
    fn unknown_provenance_or_unavailable_company_membership_never_means_automation() {
        let mut facts = baseline();
        facts.loss.members[1].provenance = ConversationProvenance::Unknown;
        assert_eq!(facts.eligible().unwrap_err(), Deferral::UnknownProvenance);
        facts.loss.members[1].provenance = ConversationProvenance::AutomationOnly;
        facts
            .dialogue
            .get_mut(&SessionRef::parse("t3:side-chat").unwrap())
            .unwrap()
            .membership = Membership::Unavailable;
        assert_eq!(
            facts.eligible().unwrap_err(),
            Deferral::MembershipUnavailable
        );
    }
    #[test]
    fn company_bound_automation_requires_current_dialogue_capture() {
        let mut facts = baseline();
        facts
            .dialogue
            .get_mut(&SessionRef::parse("t3:side-chat").unwrap())
            .unwrap()
            .membership = Membership::Confirmed;
        assert_eq!(facts.eligible().unwrap_err(), Deferral::CaptureAbsent);
    }
    #[test]
    fn dialogue_capture_must_match_the_observed_revision_and_current_selection() {
        for capture in [
            Capture::Absent,
            Capture::Incomplete,
            Capture::Stale,
            Capture::Disabled,
            Capture::Failed {
                detail: "unavailable".into(),
            },
        ] {
            let mut facts = baseline();
            facts
                .dialogue
                .get_mut(&SessionRef::parse("t3:deleted-source").unwrap())
                .unwrap()
                .capture = capture;
            assert!(facts.eligible().is_err());
        }
        let mut facts = baseline();
        facts.loss.members[0].dialogue.as_mut().unwrap().revision =
            DialogueRevision::new("edited".into());
        assert_eq!(facts.eligible().unwrap_err(), Deferral::CaptureStale);
        let mut facts = baseline();
        facts
            .dialogue
            .get_mut(&SessionRef::parse("t3:root").unwrap())
            .unwrap()
            .selection =
            SelectionRevision::current(&MembershipRevision::new("changed-membership".into()));
        assert_eq!(facts.eligible().unwrap_err(), Deferral::CaptureStale);
    }
    #[test]
    fn changed_execution_requires_new_independent_completion_even_with_current_dialogue() {
        let mut facts = baseline();
        facts.loss.members[1].execution = ExecutionRevision::new("new-execution".into());
        assert_eq!(facts.eligible().unwrap_err(), Deferral::ExtractionStale);
        facts.complete();
        assert!(facts.eligible().is_ok());
    }
    #[test]
    fn completion_must_match_the_exact_home_and_full_loss_set() {
        let mut facts = baseline();
        if let BehavioralCompletion::Completed { coverage, .. } = &mut facts.extraction {
            coverage.home = "/other/home".into();
        }
        assert_eq!(facts.eligible().unwrap_err(), Deferral::ExtractionStale);
        facts.complete();
        if let BehavioralCompletion::Completed { coverage, .. } = &mut facts.extraction {
            coverage.members.remove(&facts.loss.members[2].session);
        }
        assert_eq!(facts.eligible().unwrap_err(), Deferral::ExtractionStale);
    }
    #[test]
    fn absent_disabled_pending_unsupported_and_failed_extractors_all_defer() {
        for (answer, cause) in [
            (
                BehavioralCompletion::Unavailable,
                Deferral::ExtractionUnavailable,
            ),
            (BehavioralCompletion::Disabled, Deferral::ExtractionDisabled),
            (BehavioralCompletion::Pending, Deferral::ExtractionPending),
            (
                BehavioralCompletion::Unsupported,
                Deferral::ExtractionUnsupported,
            ),
            (
                BehavioralCompletion::Failed {
                    detail: "owner unavailable".into(),
                },
                Deferral::ExtractionFailed,
            ),
        ] {
            let mut facts = baseline();
            facts.extraction = answer;
            assert_eq!(facts.eligible().unwrap_err(), cause);
        }
    }
}
