//! The workflow context: a facts-only ledger over recorded evidence and
//! repository state, paired with the three hard integrity invariants and
//! runner assignment (`docs/project/spec/domain/workflow.md`).
//!
//! Code owns facts, the three integrity invariants (no interference,
//! independent exact-SHA review gate at integrate, human-owned approval
//! gates), and runner dispatch. All activity routing lives in prose
//! procedures for the unified `todo-owner`.

mod _coverage;
mod _finding;
mod _flavor;
mod _held;
mod _observe;
mod _provider;
mod _schema;
mod _service;
mod _standing;
#[cfg(test)]
pub(crate) mod _testing;

pub use _coverage::{
    Approved, Coverage, CoverageEvidence, CoveringItem, CoveringKind, GateHoldEvidence,
    OwnerGatedPull, UncoveredCommit, coverage, gate_holds,
};
pub use _finding::{Finding, Problem};
pub use _flavor::{Flavor, FlavorError, WORKFLOW_FILE};
pub use _held::held;
pub use _observe::ObservationError;
pub(crate) use _observe::{
    check_handoff_evidence, require_independent, require_independent_prd_reviewer,
};
pub use _provider::{
    ApprovalStatus, ArtifactFact, AttemptFact, BuildReviewBinding, BuildReviewFact, DriftStatus,
    GatesFact, IntegrateGateStatus, IrreversibilityFact, PrerequisiteFact, PrerequisiteStanding,
    ReviewFact, TodoLedger, VerificationBinding, VerificationFact, WorkspaceFact,
    authorized_task_plan, current_irreversibility_sign_off, dispatch_phase,
    irreversibility_sign_off_owed, prd_approval_satisfied, task_approval_satisfied,
    waiting_for_human_approval, waiting_for_irreversibility_sign_off,
};
pub(crate) use _provider::{current_prd_review, prd_waiting_for_human_approval, standings};
pub use _schema::WorkflowSchema;
pub use _service::{
    Pickup, SelectedFlavorRoles, WorkEntry, Workflow, WorkflowError, related_evidence,
    todos_enabled,
};
