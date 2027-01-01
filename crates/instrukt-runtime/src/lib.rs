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

pub use _adapter::{
    CapacityReport, CapacityWatch, EndedTurn, EndedTurnOutcome, PressureReport, PressureWatch,
    Readiness, RuntimeAdapter, SessionPlaces,
};
pub use _diagnostics::{NativeCause, NativeDiagnostic, diagnose, reference};
pub use _error::{DispatchError, ExecutionRootCause, RuntimeError};
pub use _lifecycle::ThreadLifecycle;
pub use _registry::{RuntimeFactory, RuntimeRegistry};
pub use _types::{
    ActiveTurn, Capability, CapacityOutcome, CapacityResult, DeliveryRealization,
    ExecutionRootMode, ExecutionRootStatus, HostPressure, HostRoom, HostStrain, InputObservation,
    InputState, LaunchInteractionMode, LaunchRuntimeMode, NativeActivity, NativeLaunch,
    ObservedSnapshot, ObservedTurn, OpeningInput, OpeningText, Presence, PressureLevel,
    ProjectClone, ProviderFacts, ProviderSnapshot, RUNTIME_COMMAND_TIMEOUT, ReportedModel,
    ResolvedLaunchModes, RuntimeEnvironment, RuntimeStart, SelectionOperation, SendEvidence,
    SessionPlace, SessionState, Thread, TurnFile, TurnState, TypedInput, UsageWindow,
    WorktreeActivity, WorktreeRequest,
};
