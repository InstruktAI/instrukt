//! Optional native deletion observations and fixed-command reconciliation.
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
    Absent,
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

/// Durable caller-owned intent; retries and reconciliation retain this identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeCommand {
    pub id: PurgeCommandId,
    pub observed: LossSet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cleanup {
    Pending,
    Failed,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PurgeOutcome {
    Unsupported {
        reason: PurgeUnsupported,
    },
    Changed,
    Absent,
    Unsubmitted,
    Accepted,
    Uncertain,
    Rejected,
    Deleted {
        affected: Vec<SessionRef>,
        cleanup: Cleanup,
    },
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
        command: &PurgeCommand,
        now: Timestamp,
    ) -> Result<PurgeOutcome, crate::RuntimeError>;
    fn reconcile(&self, command: &PurgeCommand) -> Result<PurgeOutcome, crate::RuntimeError>;
}
