//! Runtime-neutral re-exports plus runner-owned assignment wrappers.
use std::path::Path;

use instrukt_core::ids::SessionRef;
pub use instrukt_runtime::{
    ActiveTurn, Capability, CapacityOutcome, CapacityReport, CapacityResult, CapacityWatch,
    DeliveryRealization, DispatchError, EndedTurn, EndedTurnOutcome, ExecutionRootCause,
    ExecutionRootMode, ExecutionRootStatus, HostPressure, HostRoom, HostStrain, InputObservation,
    InputState, LaunchInteractionMode, LaunchRuntimeMode, NativeActivity, NativeCause,
    NativeDiagnostic, NativeLaunch, ObservedSnapshot, ObservedTurn, OpeningInput, OpeningText,
    Presence, PressureLevel, PressureReport, PressureWatch, ProjectClone, ProviderFacts,
    ProviderSnapshot, RUNTIME_COMMAND_TIMEOUT, Readiness, ReportedModel, ResolvedLaunchModes,
    RuntimeAdapter, RuntimeError, RuntimeFactory, RuntimeRegistry, RuntimeStart,
    SelectionOperation, SendEvidence, SessionPlace, SessionPlaces, SessionState, Thread,
    ThreadLifecycle, TurnFile, TurnState, TypedInput, UsageWindow, WorktreeRequest, diagnose,
    reference,
};
pub use instrukt_runtime::{cold_text, purge};

/// Reconstruct the preceding driver's label from its retained role and phase placement.
/// This historical format uses the original phase branch, never a current todo slug.
pub fn legacy_driver_title(role: &str, branch: &str, key: &str) -> Option<String> {
    let slug = branch.strip_suffix("/work")?;
    if role.is_empty() || slug.is_empty() || key.is_empty() {
        return None;
    }
    Some(format!("{role} · {slug} · {key}"))
}

/// Operations use structured facts; no user input is executable command text.
pub struct RuntimeAssignment<'a> {
    pub bindings: Option<&'a dyn crate::interfaces::SessionBindings>,
    pub invocation: &'a crate::keyed::RuntimeInvocation,
    pub project: Option<&'a str>,
    pub request: &'a RuntimeStart,
    /// An existing linked worktree of `request.checkout` to attach on initial
    /// launch; persisted on [`NativeLaunch::existing_worktree`].
    pub existing_worktree: Option<&'a Path>,
    /// Files riding in memory beside `request` for this opening turn; never
    /// persisted in `runtime_bindings.request` or `runtime_generations.request`.
    pub turn_files: &'a [TurnFile],
    pub now: jiff::Timestamp,
}

pub struct FollowupAssignment<'a> {
    pub bindings: Option<&'a dyn crate::interfaces::SessionBindings>,
    pub original_request: Option<&'a RuntimeStart>,
    pub invocation: &'a crate::keyed::RuntimeInvocation,
    pub request: &'a RuntimeStart,
    pub session: &'a SessionRef,
    pub worktree_path: Option<&'a Path>,
    pub project: Option<&'a str>,
    pub now: jiff::Timestamp,
}
