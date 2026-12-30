//! Declarations, closed cause vocabularies, and envelope builders for the
//! ten `instrukt.upkeep.*` platform lifecycle families
//! (`project/instrukt/spec/domain/runner`).

use std::collections::BTreeSet;

use instrukt_core::event_type::DeliveryKind;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::interfaces::UpdateFailureStage;
use instrukt_runtime::HostStrain;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::events::{
    DataField, DataFieldType, DataValueKind, EmissionContext, EnvelopeError, EventDeclaration,
    EventEnvelope, EventHome, EventRef, HomeKind, LifecycleState, ProducerEvent, ReferenceKind,
    StateDeclaration,
};

/// Each maintenance-attention upkeep area corresponds to one platform lifecycle
/// family (`instrukt.upkeep.<area>.{stalled,recovered}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpkeepArea {
    Checkout,
    Publication,
    GraphHandoff,
    Reclamation,
    Proposals,
    ReviewReadiness,
    Backup,
    SelfUpdate,
    DiskHeadroom,
    HostPressure,
}

impl UpkeepArea {
    pub const ALL: [Self; 10] = [
        Self::Checkout,
        Self::Publication,
        Self::GraphHandoff,
        Self::Reclamation,
        Self::Proposals,
        Self::ReviewReadiness,
        Self::Backup,
        Self::SelfUpdate,
        Self::DiskHeadroom,
        Self::HostPressure,
    ];

    pub const fn family(self) -> &'static str {
        match self {
            Self::Checkout => "instrukt.upkeep.checkout",
            Self::Publication => "instrukt.upkeep.publication",
            Self::GraphHandoff => "instrukt.upkeep.graph_handoff",
            Self::Reclamation => "instrukt.upkeep.reclamation",
            Self::Proposals => "instrukt.upkeep.proposals",
            Self::ReviewReadiness => "instrukt.upkeep.review_readiness",
            Self::Backup => "instrukt.upkeep.backup",
            Self::SelfUpdate => "instrukt.upkeep.self_update",
            Self::DiskHeadroom => "instrukt.upkeep.disk_headroom",
            Self::HostPressure => "instrukt.upkeep.host_pressure",
        }
    }

    pub const fn stalled_type(self) -> &'static str {
        match self {
            Self::Checkout => "instrukt.upkeep.checkout.stalled",
            Self::Publication => "instrukt.upkeep.publication.stalled",
            Self::GraphHandoff => "instrukt.upkeep.graph_handoff.stalled",
            Self::Reclamation => "instrukt.upkeep.reclamation.stalled",
            Self::Proposals => "instrukt.upkeep.proposals.stalled",
            Self::ReviewReadiness => "instrukt.upkeep.review_readiness.stalled",
            Self::Backup => "instrukt.upkeep.backup.stalled",
            Self::SelfUpdate => "instrukt.upkeep.self_update.stalled",
            Self::DiskHeadroom => "instrukt.upkeep.disk_headroom.stalled",
            Self::HostPressure => "instrukt.upkeep.host_pressure.stalled",
        }
    }

    pub const fn recovered_type(self) -> &'static str {
        match self {
            Self::Checkout => "instrukt.upkeep.checkout.recovered",
            Self::Publication => "instrukt.upkeep.publication.recovered",
            Self::GraphHandoff => "instrukt.upkeep.graph_handoff.recovered",
            Self::Reclamation => "instrukt.upkeep.reclamation.recovered",
            Self::Proposals => "instrukt.upkeep.proposals.recovered",
            Self::ReviewReadiness => "instrukt.upkeep.review_readiness.recovered",
            Self::Backup => "instrukt.upkeep.backup.recovered",
            Self::SelfUpdate => "instrukt.upkeep.self_update.recovered",
            Self::DiskHeadroom => "instrukt.upkeep.disk_headroom.recovered",
            Self::HostPressure => "instrukt.upkeep.host_pressure.recovered",
        }
    }

    pub const fn is_project(self) -> bool {
        matches!(
            self,
            Self::Checkout
                | Self::Publication
                | Self::GraphHandoff
                | Self::Reclamation
                | Self::Proposals
                | Self::ReviewReadiness
        )
    }

    pub fn stalled_declaration(self) -> EventDeclaration {
        match self {
            Self::Checkout => CheckoutStalled::declaration(),
            Self::Publication => PublicationStalled::declaration(),
            Self::GraphHandoff => GraphHandoffStalled::declaration(),
            Self::Reclamation => ReclamationStalled::declaration(),
            Self::Proposals => ProposalsStalled::declaration(),
            Self::ReviewReadiness => ReviewReadinessStalled::declaration(),
            Self::Backup => BackupStalled::declaration(),
            Self::SelfUpdate => SelfUpdateStalled::declaration(),
            Self::DiskHeadroom => DiskHeadroomStalled::declaration(),
            Self::HostPressure => HostPressureStalled::declaration(),
        }
    }

    pub fn recovered_declaration(self) -> EventDeclaration {
        let description = match self {
            Self::Checkout => "A project's canonical checkout upkeep proceeded again.",
            Self::Publication => {
                "A project's published documentation caught up to its canonical branch head."
            }
            Self::GraphHandoff => {
                "A project's revision handoff to blueprint graph generation succeeded again."
            }
            Self::Reclamation => "Owed worktree and branch reclamation for a project cleared.",
            Self::Proposals => "A company home's knowledge proposal upkeep proceeded again.",
            Self::ReviewReadiness => {
                "Automatic review readiness is met again for an opted-in project."
            }
            Self::Backup => "This computer's home backup standing is healthy again.",
            Self::SelfUpdate => "This computer's automatic self-update standing cleared.",
            Self::DiskHeadroom => {
                "This computer's monitored volumes recovered above the disk headroom recovery mark."
            }
            Self::HostPressure => {
                "This computer's processor and memory pressure returned to normal."
            }
        };
        let (subject_kind, home_kinds, data_fields) = if self.is_project() {
            (
                Some(ReferenceKind::Project),
                vec![HomeKind::Project],
                vec![
                    DataField::of::<ProjectSlug>("project"),
                    DataField::of::<String>("stuck_state"),
                ],
            )
        } else {
            (
                Some(ReferenceKind::Install),
                Vec::new(),
                vec![DataField::of::<String>("stuck_state")],
            )
        };
        EventDeclaration {
            name: self.recovered_type().into(),
            delivery_kind: DeliveryKind::State,
            version: 1,
            description: description.into(),
            subject_kind,
            home_kinds,
            data_fields,
            related_kinds: Vec::new(),
            state: Some(StateDeclaration::new(
                self.family(),
                LifecycleState::Recovered,
            )),
        }
    }
}

/// All 20 `instrukt.upkeep.*` declarations for builtin catalog registration.
pub fn declarations() -> Vec<EventDeclaration> {
    let mut out = Vec::with_capacity(UpkeepArea::ALL.len() * 2);
    for area in UpkeepArea::ALL {
        out.push(area.stalled_declaration());
        out.push(area.recovered_declaration());
    }
    out
}

macro_rules! string_field_type {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl DataFieldType for $ty {
                const KIND: DataValueKind = DataValueKind::String;
            }
        )+
    };
}

/// Refusal kind for a canonical checkout obstruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutRefusal {
    LocalChanges,
    WrongBranch,
    Diverged,
    FastForwardFailed,
    RemoteUnobservable,
}

impl CheckoutRefusal {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalChanges => "local_changes",
            Self::WrongBranch => "wrong_branch",
            Self::Diverged => "diverged",
            Self::FastForwardFailed => "fast_forward_failed",
            Self::RemoteUnobservable => "remote_unobservable",
        }
    }
}

/// Observed hook-started sync outcome when publication lags canonical main.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicationOutcome {
    Failed,
    TimedOut,
    NotStarted,
    Succeeded,
    None,
}

impl PublicationOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::NotStarted => "not_started",
            Self::Succeeded => "succeeded",
            Self::None => "none",
        }
    }
}

/// Stuck cause for an owed worktree or branch reclamation item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReclamationCause {
    Uncommitted,
    Locked,
    Tracked,
    NotIgnored,
    GitDirectory,
    ThroughLink,
    RuntimeActivityUnsupported,
}

impl ReclamationCause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Uncommitted => "uncommitted",
            Self::Locked => "locked",
            Self::Tracked => "tracked",
            Self::NotIgnored => "not_ignored",
            Self::GitDirectory => "git_directory",
            Self::ThroughLink => "through_link",
            Self::RuntimeActivityUnsupported => "runtime_activity_unsupported",
        }
    }
}

/// Cause blocking a company home's knowledge proposal upkeep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalBlockCause {
    ReadinessUnmet,
    OpeningRefused,
    HandoffFailed,
}

impl ProposalBlockCause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadinessUnmet => "readiness_unmet",
            Self::OpeningRefused => "opening_refused",
            Self::HandoffFailed => "handoff_failed",
        }
    }
}

/// Stuck standing of this computer's home backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupObstructionStanding {
    Failed,
    Stale,
    BookkeepingUnreadable,
}

impl BackupObstructionStanding {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Stale => "stale",
            Self::BookkeepingUnreadable => "bookkeeping_unreadable",
        }
    }
}

/// Failed stage of this computer's automatic self-update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelfUpdateStage {
    Poll,
    Install,
    Converge,
    Assessment,
}

impl SelfUpdateStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Poll => "poll",
            Self::Install => "install",
            Self::Converge => "converge",
            Self::Assessment => "assessment",
        }
    }
}

impl From<UpdateFailureStage> for SelfUpdateStage {
    fn from(stage: UpdateFailureStage) -> Self {
        match stage {
            UpdateFailureStage::Poll => Self::Poll,
            UpdateFailureStage::Install => Self::Install,
            UpdateFailureStage::Converge => Self::Converge,
            UpdateFailureStage::Assessment => Self::Assessment,
        }
    }
}

string_field_type!(
    CheckoutRefusal,
    PublicationOutcome,
    ReclamationCause,
    ProposalBlockCause,
    BackupObstructionStanding,
    SelfUpdateStage,
    HostStrain,
);

/// One owed worktree or branch item that reclamation cannot clear on retry.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ReclamationOwedItem {
    pub what: String,
    pub cause: ReclamationCause,
}

/// One blocked proposal item in a company home's review pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalBlockedItem {
    pub target: String,
    pub cause: ProposalBlockCause,
    pub finding: String,
}

/// Payload for `instrukt.upkeep.checkout.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutStalled {
    pub project: ProjectSlug,
    pub stuck_state: String,
    pub refusal: CheckoutRefusal,
    pub branch: String,
    pub checked_out: Option<String>,
    pub local_head: Option<String>,
    pub remote_main: Option<String>,
    pub changed_paths: Vec<String>,
    pub remote_holds_changes: Option<bool>,
    pub clean: Option<bool>,
    pub unique_commits: Vec<String>,
    pub failure: Option<String>,
}

impl CheckoutStalled {
    pub fn declaration() -> EventDeclaration {
        project_stalled_declaration(
            UpkeepArea::Checkout,
            "A project's canonical checkout could not be brought to observed remote main.",
            vec![
                DataField::of::<ProjectSlug>("project"),
                DataField::of::<String>("stuck_state"),
                DataField::of::<CheckoutRefusal>("refusal"),
                DataField::of::<String>("branch"),
                DataField::of::<Option<String>>("checked_out"),
                DataField::of::<Option<String>>("local_head"),
                DataField::of::<Option<String>>("remote_main"),
                DataField::of::<Vec<String>>("changed_paths"),
                DataField::of::<Option<bool>>("remote_holds_changes"),
                DataField::of::<Option<bool>>("clean"),
                DataField::of::<Vec<String>>("unique_commits"),
                DataField::of::<Option<String>>("failure"),
            ],
        )
    }
}

/// Payload for `instrukt.upkeep.publication.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicationStalled {
    pub project: ProjectSlug,
    pub stuck_state: String,
    pub revision: String,
    pub published: Option<String>,
    pub outcome: PublicationOutcome,
    pub exit_code: Option<i64>,
    pub failure: Option<String>,
}

impl PublicationStalled {
    pub fn declaration() -> EventDeclaration {
        project_stalled_declaration(
            UpkeepArea::Publication,
            "A project's published documentation remained behind its canonical branch head.",
            vec![
                DataField::of::<ProjectSlug>("project"),
                DataField::of::<String>("stuck_state"),
                DataField::of::<String>("revision"),
                DataField::of::<Option<String>>("published"),
                DataField::of::<PublicationOutcome>("outcome"),
                DataField::of::<Option<i64>>("exit_code"),
                DataField::of::<Option<String>>("failure"),
            ],
        )
    }
}

/// Payload for `instrukt.upkeep.graph_handoff.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphHandoffStalled {
    pub project: ProjectSlug,
    pub stuck_state: String,
    pub revision: String,
    pub failure: String,
}

impl GraphHandoffStalled {
    pub fn declaration() -> EventDeclaration {
        project_stalled_declaration(
            UpkeepArea::GraphHandoff,
            "Handing a project's canonical revision to blueprint graph generation failed.",
            vec![
                DataField::of::<ProjectSlug>("project"),
                DataField::of::<String>("stuck_state"),
                DataField::of::<String>("revision"),
                DataField::of::<String>("failure"),
            ],
        )
    }
}

/// Payload for `instrukt.upkeep.reclamation.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReclamationStalled {
    pub project: ProjectSlug,
    pub stuck_state: String,
    pub owed: Vec<ReclamationOwedItem>,
}

impl ReclamationStalled {
    pub fn declaration() -> EventDeclaration {
        project_stalled_declaration(
            UpkeepArea::Reclamation,
            "Worktree or branch reclamation owed for a project could not be carried out.",
            vec![
                DataField::of::<ProjectSlug>("project"),
                DataField::of::<String>("stuck_state"),
                DataField::of::<Vec<ReclamationOwedItem>>("owed"),
            ],
        )
    }
}

/// Payload for `instrukt.upkeep.proposals.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalsStalled {
    pub project: ProjectSlug,
    pub stuck_state: String,
    pub blocked: Vec<ProposalBlockedItem>,
}

impl ProposalsStalled {
    pub fn declaration() -> EventDeclaration {
        project_stalled_declaration(
            UpkeepArea::Proposals,
            "A company home's knowledge proposals could not be opened or handed off.",
            vec![
                DataField::of::<ProjectSlug>("project"),
                DataField::of::<String>("stuck_state"),
                DataField::of::<Vec<ProposalBlockedItem>>("blocked"),
            ],
        )
    }
}

/// Payload for `instrukt.upkeep.review_readiness.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewReadinessStalled {
    pub project: ProjectSlug,
    pub stuck_state: String,
    pub finding: String,
}

impl ReviewReadinessStalled {
    pub fn declaration() -> EventDeclaration {
        project_stalled_declaration(
            UpkeepArea::ReviewReadiness,
            "Automatic review readiness is unmet for an opted-in project.",
            vec![
                DataField::of::<ProjectSlug>("project"),
                DataField::of::<String>("stuck_state"),
                DataField::of::<String>("finding"),
            ],
        )
    }
}

/// Payload for `instrukt.upkeep.backup.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupStalled {
    pub stuck_state: String,
    pub standing: BackupObstructionStanding,
    pub stale: bool,
    pub last_success: Option<Timestamp>,
    pub failure: Option<String>,
}

impl BackupStalled {
    pub fn declaration() -> EventDeclaration {
        install_stalled_declaration(
            UpkeepArea::Backup,
            "This computer's home backup failed, became stale, or has unreadable bookkeeping.",
            vec![
                DataField::of::<String>("stuck_state"),
                DataField::of::<BackupObstructionStanding>("standing"),
                DataField::of::<bool>("stale"),
                DataField::of::<Option<Timestamp>>("last_success"),
                DataField::of::<Option<String>>("failure"),
            ],
        )
    }
}

/// Payload for `instrukt.upkeep.self_update.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfUpdateStalled {
    pub stuck_state: String,
    pub stage: SelfUpdateStage,
    pub active_release: String,
    pub failure: String,
}

impl SelfUpdateStalled {
    pub fn declaration() -> EventDeclaration {
        install_stalled_declaration(
            UpkeepArea::SelfUpdate,
            "A stage of this computer's automatic self-update failed.",
            vec![
                DataField::of::<String>("stuck_state"),
                DataField::of::<SelfUpdateStage>("stage"),
                DataField::of::<String>("active_release"),
                DataField::of::<String>("failure"),
            ],
        )
    }
}

/// Maximum ranked directory estimates carried by `instrukt.upkeep.disk_headroom.stalled`.
pub const MAX_DISK_DIRECTORIES: usize = 8;

/// Maximum encoded JSON byte size admitted for `instrukt.upkeep.disk_headroom.stalled` data.
pub const MAX_DISK_STALLED_JSON_BYTES: usize = 2048;

/// Bounded opaque reference to the affected volume on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskVolumeRef {
    pub device: u64,
    pub root: String,
}

impl DataFieldType for DiskVolumeRef {
    const KIND: DataValueKind = DataValueKind::Object;
}

/// One bounded ranked directory estimate on the affected volume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskDirectoryEstimate {
    pub label: String,
    pub size_bytes: u64,
}

/// Payload for `instrukt.upkeep.disk_headroom.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskHeadroomStalled {
    pub stuck_state: String,
    pub floor_bytes: u64,
    pub available_bytes: u64,
    pub volume: DiskVolumeRef,
    pub directories: Vec<DiskDirectoryEstimate>,
    pub partial: bool,
}

impl DiskHeadroomStalled {
    pub fn declaration() -> EventDeclaration {
        install_stalled_declaration(
            UpkeepArea::DiskHeadroom,
            "A monitored volume remained below the configured disk headroom floor after owned reclamation.",
            vec![
                DataField::of::<String>("stuck_state"),
                DataField::of::<u64>("floor_bytes"),
                DataField::of::<u64>("available_bytes"),
                DataField::of::<DiskVolumeRef>("volume"),
                DataField::of::<Vec<DiskDirectoryEstimate>>("directories"),
                DataField::of::<bool>("partial"),
            ],
        )
    }
}

/// Validates semantic invariants on a decoded [`DiskHeadroomStalled`] payload.
/// Errors are static strings and never echo untrusted values.
pub fn validate_disk_headroom_stalled_payload(
    payload: &DiskHeadroomStalled,
) -> Result<(), &'static str> {
    if payload.stuck_state.len() != 64
        || !payload
            .stuck_state
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("invalid disk_headroom.stalled payload: invalid stuck_state");
    }
    if payload.floor_bytes == 0 || payload.available_bytes >= payload.floor_bytes {
        return Err(
            "invalid disk_headroom.stalled payload: measurements do not represent a breach",
        );
    }
    if !crate::host_resources::is_valid_root_label(&payload.volume.root) {
        return Err("invalid disk_headroom.stalled payload: invalid volume root label");
    }
    if payload.directories.len() > MAX_DISK_DIRECTORIES {
        return Err("invalid disk_headroom.stalled payload: too many directory estimates");
    }
    let mut seen = BTreeSet::new();
    for entry in &payload.directories {
        if !crate::host_resources::is_valid_root_label(&entry.label) {
            return Err("invalid disk_headroom.stalled payload: invalid directory label");
        }
        if !seen.insert(entry.label.as_str()) {
            return Err("invalid disk_headroom.stalled payload: duplicate directory label");
        }
    }
    Ok(())
}

/// Decodes and strictly validates an untrusted `instrukt.upkeep.disk_headroom.stalled`
/// event data object. Enforces a wire byte cap, rejects unknown fields, and
/// returns static error strings without echoing untrusted values.
pub fn validate_disk_headroom_stalled(
    data: &Map<String, Value>,
) -> Result<DiskHeadroomStalled, &'static str> {
    let encoded = serde_json::to_vec(data)
        .map_err(|_| "invalid disk_headroom.stalled payload: unreadable json")?;
    if encoded.len() > MAX_DISK_STALLED_JSON_BYTES {
        return Err("invalid disk_headroom.stalled payload: exceeds maximum size");
    }
    let payload: DiskHeadroomStalled = serde_json::from_slice(&encoded)
        .map_err(|_| "invalid disk_headroom.stalled payload: malformed schema")?;
    validate_disk_headroom_stalled_payload(&payload)?;
    Ok(payload)
}

/// Payload for `instrukt.upkeep.host_pressure.stalled`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostPressureStalled {
    pub stuck_state: String,
    pub strains: Vec<HostStrain>,
    pub since: Timestamp,
}

impl HostPressureStalled {
    pub fn declaration() -> EventDeclaration {
        install_stalled_declaration(
            UpkeepArea::HostPressure,
            "This computer's processor or memory remained severely overloaded past the sustained threshold.",
            vec![
                DataField::of::<String>("stuck_state"),
                DataField::of::<Vec<HostStrain>>("strains"),
                DataField::of::<Timestamp>("since"),
            ],
        )
    }
}

/// Validates semantic invariants on a decoded [`HostPressureStalled`] payload.
pub fn validate_host_pressure_stalled_payload(
    payload: &HostPressureStalled,
) -> Result<(), &'static str> {
    if payload.stuck_state.len() != 64
        || !payload
            .stuck_state
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("invalid host_pressure.stalled payload: invalid stuck_state");
    }
    if payload.strains.is_empty() || payload.strains.len() > 2 {
        return Err("invalid host_pressure.stalled payload: invalid strains");
    }
    let mut seen = BTreeSet::new();
    for strain in &payload.strains {
        if !matches!(strain, HostStrain::Processor | HostStrain::Memory) {
            return Err("invalid host_pressure.stalled payload: unexpected strain");
        }
        if !seen.insert(*strain) {
            return Err("invalid host_pressure.stalled payload: duplicate strain");
        }
    }
    Ok(())
}

/// Decodes and validates an `instrukt.upkeep.host_pressure.stalled` event data object.
pub fn validate_host_pressure_stalled(
    data: &Map<String, Value>,
) -> Result<HostPressureStalled, &'static str> {
    let encoded = serde_json::to_vec(data)
        .map_err(|_| "invalid host_pressure.stalled payload: unreadable json")?;
    if encoded.len() > 1024 {
        return Err("invalid host_pressure.stalled payload: exceeds maximum size");
    }
    let payload: HostPressureStalled = serde_json::from_slice(&encoded)
        .map_err(|_| "invalid host_pressure.stalled payload: malformed schema")?;
    validate_host_pressure_stalled_payload(&payload)?;
    Ok(payload)
}

/// Payload for `instrukt.upkeep.<project-area>.recovered`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectUpkeepRecovered {
    pub project: ProjectSlug,
    pub stuck_state: String,
}

/// Payload for `instrukt.upkeep.<install-area>.recovered`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallUpkeepRecovered {
    pub stuck_state: String,
}

/// Any typed upkeep `stalled` or `recovered` fact ready to construct a
/// declaration-validated canonical [`EventEnvelope`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpkeepFact {
    CheckoutStalled(CheckoutStalled),
    PublicationStalled(PublicationStalled),
    GraphHandoffStalled(GraphHandoffStalled),
    ReclamationStalled(ReclamationStalled),
    ProposalsStalled(ProposalsStalled),
    ReviewReadinessStalled(ReviewReadinessStalled),
    BackupStalled(BackupStalled),
    SelfUpdateStalled(SelfUpdateStalled),
    DiskHeadroomStalled(DiskHeadroomStalled),
    HostPressureStalled(HostPressureStalled),
    ProjectRecovered {
        area: UpkeepArea,
        payload: ProjectUpkeepRecovered,
    },
    InstallRecovered {
        area: UpkeepArea,
        payload: InstallUpkeepRecovered,
    },
}

impl UpkeepFact {
    pub fn area(&self) -> UpkeepArea {
        match self {
            Self::CheckoutStalled(_) => UpkeepArea::Checkout,
            Self::PublicationStalled(_) => UpkeepArea::Publication,
            Self::GraphHandoffStalled(_) => UpkeepArea::GraphHandoff,
            Self::ReclamationStalled(_) => UpkeepArea::Reclamation,
            Self::ProposalsStalled(_) => UpkeepArea::Proposals,
            Self::ReviewReadinessStalled(_) => UpkeepArea::ReviewReadiness,
            Self::BackupStalled(_) => UpkeepArea::Backup,
            Self::SelfUpdateStalled(_) => UpkeepArea::SelfUpdate,
            Self::DiskHeadroomStalled(_) => UpkeepArea::DiskHeadroom,
            Self::HostPressureStalled(_) => UpkeepArea::HostPressure,
            Self::ProjectRecovered { area, .. } | Self::InstallRecovered { area, .. } => *area,
        }
    }

    pub fn declaration(&self) -> EventDeclaration {
        match self {
            Self::CheckoutStalled(_) => CheckoutStalled::declaration(),
            Self::PublicationStalled(_) => PublicationStalled::declaration(),
            Self::GraphHandoffStalled(_) => GraphHandoffStalled::declaration(),
            Self::ReclamationStalled(_) => ReclamationStalled::declaration(),
            Self::ProposalsStalled(_) => ProposalsStalled::declaration(),
            Self::ReviewReadinessStalled(_) => ReviewReadinessStalled::declaration(),
            Self::BackupStalled(_) => BackupStalled::declaration(),
            Self::SelfUpdateStalled(_) => SelfUpdateStalled::declaration(),
            Self::DiskHeadroomStalled(_) => DiskHeadroomStalled::declaration(),
            Self::HostPressureStalled(_) => HostPressureStalled::declaration(),
            Self::ProjectRecovered { area, .. } | Self::InstallRecovered { area, .. } => {
                area.recovered_declaration()
            }
        }
    }

    /// Construct a declaration-validated envelope with a caller-supplied
    /// predecessor-chained occurrence ID.
    pub fn envelope(
        &self,
        context: &EmissionContext,
        occurrence_id: String,
    ) -> Result<EventEnvelope, EnvelopeError> {
        let (subject, home, value) = match self {
            Self::CheckoutStalled(p) => (
                project_subject(&p.project)?,
                EventHome::Project(p.project.clone()),
                serde_json::to_value(p)?,
            ),
            Self::PublicationStalled(p) => (
                project_subject(&p.project)?,
                EventHome::Project(p.project.clone()),
                serde_json::to_value(p)?,
            ),
            Self::GraphHandoffStalled(p) => (
                project_subject(&p.project)?,
                EventHome::Project(p.project.clone()),
                serde_json::to_value(p)?,
            ),
            Self::ReclamationStalled(p) => (
                project_subject(&p.project)?,
                EventHome::Project(p.project.clone()),
                serde_json::to_value(p)?,
            ),
            Self::ProposalsStalled(p) => (
                project_subject(&p.project)?,
                EventHome::Project(p.project.clone()),
                serde_json::to_value(p)?,
            ),
            Self::ReviewReadinessStalled(p) => (
                project_subject(&p.project)?,
                EventHome::Project(p.project.clone()),
                serde_json::to_value(p)?,
            ),
            Self::BackupStalled(p) => (
                install_subject(&context.source)?,
                EventHome::None,
                serde_json::to_value(p)?,
            ),
            Self::SelfUpdateStalled(p) => (
                install_subject(&context.source)?,
                EventHome::None,
                serde_json::to_value(p)?,
            ),
            Self::DiskHeadroomStalled(p) => (
                install_subject(&context.source)?,
                EventHome::None,
                serde_json::to_value(p)?,
            ),
            Self::HostPressureStalled(p) => (
                install_subject(&context.source)?,
                EventHome::None,
                serde_json::to_value(p)?,
            ),
            Self::ProjectRecovered { payload, .. } => (
                project_subject(&payload.project)?,
                EventHome::Project(payload.project.clone()),
                serde_json::to_value(payload)?,
            ),
            Self::InstallRecovered { payload, .. } => (
                install_subject(&context.source)?,
                EventHome::None,
                serde_json::to_value(payload)?,
            ),
        };
        let Value::Object(data) = value else {
            return Err(EnvelopeError::Declaration(
                "upkeep facts must be an object".into(),
            ));
        };
        let mut producer = ProducerEvent::new(self.declaration(), subject, home, data);
        producer.id = Some(occurrence_id.clone());
        producer.emit(context, || occurrence_id)
    }
}

pub(crate) fn project_subject(project: &ProjectSlug) -> Result<EventRef, EnvelopeError> {
    EventRef::new(ReferenceKind::Project, project.as_str())
}

pub(crate) fn install_subject(computer: &str) -> Result<EventRef, EnvelopeError> {
    EventRef::new(ReferenceKind::Install, &format!("{computer}/instrukt"))
}

fn project_stalled_declaration(
    area: UpkeepArea,
    description: &str,
    data_fields: Vec<DataField>,
) -> EventDeclaration {
    EventDeclaration {
        name: area.stalled_type().into(),
        delivery_kind: DeliveryKind::State,
        version: 1,
        description: description.into(),
        subject_kind: Some(ReferenceKind::Project),
        home_kinds: vec![HomeKind::Project],
        data_fields,
        related_kinds: Vec::new(),
        state: Some(StateDeclaration::new(
            area.family(),
            LifecycleState::Stalled,
        )),
    }
}

fn install_stalled_declaration(
    area: UpkeepArea,
    description: &str,
    data_fields: Vec<DataField>,
) -> EventDeclaration {
    EventDeclaration {
        name: area.stalled_type().into(),
        delivery_kind: DeliveryKind::State,
        version: 1,
        description: description.into(),
        subject_kind: Some(ReferenceKind::Install),
        home_kinds: Vec::new(),
        data_fields,
        related_kinds: Vec::new(),
        state: Some(StateDeclaration::new(
            area.family(),
            LifecycleState::Stalled,
        )),
    }
}
