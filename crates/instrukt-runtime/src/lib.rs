//! Runtime-neutral facade, typed turn-observation contracts, and adapter registry.
mod _adapter;
mod _diagnostics;
mod _error;
mod _lifecycle;
mod _registry;
mod _types;
pub mod behavioral;
pub mod cold_text;
pub mod purge;

pub use _adapter::{Readiness, RuntimeAdapter};
pub use _diagnostics::{NativeCause, NativeDiagnostic, diagnose, reference};
pub use _error::{DispatchError, ExecutionRootCause, RuntimeError};
pub use _lifecycle::ThreadLifecycle;
pub use _registry::{RuntimeFactory, RuntimeRegistry};
pub use _types::{
    ActiveTurn, AssignmentEvidence, Capability, CapacityOutcome, CapacityResult, Conversation,
    DeliveryRealization, ExecutionRootMode, ExecutionRootStatus, InputObservation, InputState,
    LaunchInteractionMode, LaunchRuntimeMode, Message, NativeActivity, NativeLaunch,
    ObservedSnapshot, ObservedTurn, OpeningInput, OpeningText, Presence, ProviderFacts,
    ProviderSnapshot, RUNTIME_COMMAND_TIMEOUT, ReportedModel, ResolvedLaunchModes, RuntimeStart,
    SelectionOperation, SendEvidence, SessionState, Thread, TurnFile, TurnState, UsageWindow,
    WorktreeActivity, WorktreeRequest, WorktreeResolution, WorktreeStart, thread_title,
};
