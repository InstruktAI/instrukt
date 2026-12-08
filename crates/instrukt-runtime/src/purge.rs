//! Optional native deletion with runtime-derived identities and native attribution.
use instrukt_core::ids::SessionRef;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::cold_text::{CompleteDialogue, SourceIncarnation};

/// Revision of execution content, independent of dialogue capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExecutionRevision(String);

impl ExecutionRevision {
    pub fn new(reference: String) -> Self {
        Self(reference)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Identity of the addressed authenticated realization and connection generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RealizationId(String);

impl RealizationId {
    pub fn new(reference: String) -> Self {
        Self(reference)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PurgeCommandId(String);

impl PurgeCommandId {
    pub const RETENTION_PREFIX: &str = "instrukt-retention-purge-v1-";

    /// Connection generations and observation time are not command identity.
    pub fn derive(observed: &LossSet) -> Result<Self, crate::RuntimeError> {
        let mut members = observed.members.iter().collect::<Vec<_>>();
        members.sort_by(|a, b| a.session.cmp(&b.session));
        let revisions = members
            .iter()
            .map(|member| {
                (
                    &member.session,
                    member.kind,
                    &member.dialogue,
                    &member.execution,
                )
            })
            .collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&(
            &observed.source,
            &observed.incarnation,
            &observed.root,
            revisions,
        ))
        .map_err(|error| {
            crate::RuntimeError::Refused(format!("cannot derive purge identity: {error}"))
        })?;
        Ok(Self(format!(
            "{}{}",
            Self::RETENTION_PREFIX,
            crate::reference(&bytes)
        )))
    }

    pub fn is_retention(&self) -> bool {
        self.0
            .strip_prefix(Self::RETENTION_PREFIX)
            .is_some_and(|digest| {
                digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    }

    pub fn parse(value: impl Into<String>) -> Result<Self, crate::RuntimeError> {
        let value = value.into();
        if value.trim().is_empty() || value.trim() != value || value.contains(['\r', '\n', '\0']) {
            return Err(crate::RuntimeError::Refused(
                "invalid purge command identity".into(),
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for PurgeCommandId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LossKind {
    ThreadDeletion,
    ReleasedContent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParentDependency {
    Independent,
    Required,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationProvenance {
    HumanParticipation,
    AutomationOnly,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossMember {
    pub session: SessionRef,
    pub project_id: Option<String>,
    pub kind: LossKind,
    pub finished_at: Option<Timestamp>,
    pub latest_activity: Option<Timestamp>,
    pub quiet: Option<bool>,
    pub pinned: Option<bool>,
    pub parent_dependency: ParentDependency,
    pub provenance: ConversationProvenance,
    pub dialogue: Option<CompleteDialogue>,
    pub execution: ExecutionRevision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossSet {
    pub root: SessionRef,
    pub source: String,
    pub incarnation: SourceIncarnation,
    pub realization: RealizationId,
    pub members: Vec<LossMember>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PurgeUnsupported {
    MissingCapability,
    UnqualifiedRelease,
    UnqualifiedPlatform,
    IncompleteRealization,
    IncompatibleNativeSurface,
    IncompleteLossSet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "evidence", rename_all = "snake_case")]
pub enum PurgeObservation {
    Unsupported(PurgeUnsupported),
    ExternallyAbsent,
    Deleted(Deletion),
    Observed(LossSet),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "evidence", rename_all = "snake_case")]
pub enum PurgeInventory {
    Unsupported(PurgeUnsupported),
    Threads(Vec<InventoryThread>),
}

/// Inventory membership includes retained deleted sources. Only present roots
/// are candidates; the final observation still establishes every prerequisite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryThread {
    pub session: SessionRef,
    pub present: bool,
    pub finished_at: Option<Timestamp>,
    pub latest_activity: Option<Timestamp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cleanup {
    InProgress,
    Held,
    Failed,
    Completed,
}

/// The source generation and admitted realization an observation describes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeSource {
    pub source: String,
    pub incarnation: SourceIncarnation,
    pub realization: RealizationId,
}

/// Attribution is native evidence, never proof of dialogue capture or extraction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deletion {
    pub source: PurgeSource,
    pub root: SessionRef,
    pub command: PurgeCommandId,
    pub affected: Vec<SessionRef>,
    pub cleanup: Cleanup,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupCount {
    pub count: usize,
    pub sample: Vec<Deletion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutstandingCleanup {
    pub source: PurgeSource,
    pub in_progress: Vec<Deletion>,
    pub complete: bool,
    pub held: CleanupCount,
    pub failed: CleanupCount,
}

impl OutstandingCleanup {
    pub fn empty(source: PurgeSource) -> Self {
        Self {
            source,
            in_progress: Vec::new(),
            complete: true,
            held: CleanupCount::default(),
            failed: CleanupCount::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "evidence", rename_all = "snake_case")]
pub enum PurgeCleanup {
    Unsupported(PurgeUnsupported),
    Observed(OutstandingCleanup),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PurgeOutcome {
    Unsupported { reason: PurgeUnsupported },
    Changed,
    ExternallyAbsent,
    Unsubmitted,
    Accepted,
    Uncertain,
    Rejected,
    Deleted(Deletion),
}

pub trait Purge: Send + Sync {
    fn inventory(&self, checkout: &std::path::Path) -> Result<PurgeInventory, crate::RuntimeError>;
    fn observe(
        &self,
        target: &SessionRef,
        now: Timestamp,
    ) -> Result<PurgeObservation, crate::RuntimeError>;
    fn submit(
        &self,
        observed: &LossSet,
        command: &PurgeCommandId,
        now: Timestamp,
    ) -> Result<PurgeOutcome, crate::RuntimeError>;
    fn outstanding(&self, bound: usize) -> Result<PurgeCleanup, crate::RuntimeError>;
}

#[cfg(test)]
mod tests {
    use super::{ExecutionRevision, LossSet, PurgeCommandId};

    fn observation() -> LossSet {
        serde_json::from_value(serde_json::json!({
            "root":"t3:root", "source":"source", "incarnation":"generation",
            "realization":"connection",
            "members":[{
                "session":"t3:root", "project_id":"project", "kind":"thread_deletion",
                "finished_at":null, "latest_activity":null, "quiet":true, "pinned":false,
                "parent_dependency":"independent", "provenance":"human_participation",
                "dialogue":{"incarnation":"generation","conversation":"root","revision":"dialogue"},
                "execution":"execution"
            },{
                "session":"t3:side", "project_id":"project", "kind":"thread_deletion",
                "finished_at":null, "latest_activity":null, "quiet":true, "pinned":false,
                "parent_dependency":"independent", "provenance":"automation_only",
                "dialogue":null, "execution":"side-execution"
            }]
        }))
        .unwrap()
    }

    #[test]
    fn an_unchanged_loss_set_rederives_its_identity_across_member_order() {
        let loss = observation();
        let id = PurgeCommandId::derive(&loss).unwrap();
        assert_eq!(PurgeCommandId::derive(&loss).unwrap(), id);
        let mut reordered = loss;
        reordered.members.reverse();
        assert_eq!(PurgeCommandId::derive(&reordered).unwrap(), id);
    }

    #[test]
    fn changed_execution_cannot_replay_an_earlier_decision() {
        let mut loss = observation();
        let id = PurgeCommandId::derive(&loss).unwrap();
        loss.members[0].execution = ExecutionRevision::new("changed".into());
        assert_ne!(PurgeCommandId::derive(&loss).unwrap(), id);
    }

    #[test]
    fn changed_dialogue_cannot_replay_an_earlier_decision() {
        let mut loss = observation();
        let id = PurgeCommandId::derive(&loss).unwrap();
        loss.members[0].dialogue.as_mut().unwrap().revision =
            crate::cold_text::DialogueRevision::new("changed".into());
        assert_ne!(PurgeCommandId::derive(&loss).unwrap(), id);
    }

    #[test]
    fn a_changed_loss_member_cannot_replay_an_earlier_decision() {
        let mut loss = observation();
        let id = PurgeCommandId::derive(&loss).unwrap();
        loss.members[1].session = instrukt_core::ids::SessionRef::parse("t3:other").unwrap();
        assert_ne!(PurgeCommandId::derive(&loss).unwrap(), id);
    }

    #[test]
    fn a_replaced_source_cannot_replay_an_earlier_decision() {
        let mut loss = observation();
        let id = PurgeCommandId::derive(&loss).unwrap();
        loss.incarnation = crate::cold_text::SourceIncarnation::new("replacement".into());
        assert_ne!(PurgeCommandId::derive(&loss).unwrap(), id);
    }
}
