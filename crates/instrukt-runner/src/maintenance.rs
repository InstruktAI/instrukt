//! Maintenance attention: turning stuck mechanical upkeep into local
//! `delivery: state` platform lifecycle facts (`instrukt.upkeep.<area>.{stalled,recovered}`)
//! (`project/instrukt/spec/feature/runner/maintenance-attention`).

mod _events;

pub use _events::{
    BackupObstructionStanding, BackupStalled, CheckoutRefusal, CheckoutStalled,
    GraphHandoffStalled, InstallUpkeepRecovered, ProjectUpkeepRecovered, ProposalBlockCause,
    ProposalBlockedItem, ProposalsStalled, PublicationOutcome, PublicationStalled,
    ReclamationCause, ReclamationOwedItem, ReclamationStalled, ReviewReadinessStalled,
    SelfUpdateStage, SelfUpdateStalled, UpkeepArea, UpkeepFact, declarations,
};
