//! Runtime adapter, readiness, and optional capability traits.
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{AgentSelection, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::{RunId, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup, ConfiguredInstance};
use instrukt_core::process::ProcessError;
use jiff::Timestamp;

use crate::cold_text::ColdTextSource;
use crate::{
    Capability, CapacityOutcome, DeliveryRealization, DispatchError, ExecutionRootMode,
    ExecutionRootStatus, HostPressure, HostRoom, InputObservation, NativeDiagnostic,
    ObservedSnapshot, ProjectClone, ProviderSnapshot, RuntimeEnvironment, RuntimeError,
    RuntimeStart, SelectionOperation, SendEvidence, SessionPlace, Thread, TurnFile,
    WorktreeActivity, diagnose,
};

/// A runtime's readiness kept by the runner: refreshed on the runner's own wake,
/// never on a start.
pub trait Readiness: Send {
    fn refresh(
        &mut self,
        home: &Home,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Arc<ObservedSnapshot>, RuntimeError>;

    fn stopper(&self) -> Box<dyn Fn() + Send + Sync>;
}

/// Factual outcome of a finished agent turn reported by a runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndedTurnOutcome {
    Completed,
    Failed,
    Interrupted,
}

/// One finished agent turn observed on a runtime session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedTurn {
    /// Runtime-scoped session reference (`<runtime>:<thread_id>`).
    pub session: SessionRef,
    /// Native runtime project identity owning this session, when known.
    pub project_id: Option<String>,
    /// The finished run/turn identity.
    pub turn: RunId,
    /// Factual outcome of the ended turn (completed, failed, or interrupted).
    pub outcome: EndedTurnOutcome,
    /// When the turn completed, as the runtime recorded it.
    pub completed_at: Option<Timestamp>,
    /// True when the runtime's parent/delegation metadata marks this session
    /// as a delegated child whose parent owns its completion.
    pub delegated_child: bool,
    /// True when the thread is archived or deleted.
    pub non_present: bool,
}

/// What a [`CapacityWatch`] reports.
#[derive(Debug)]
pub enum CapacityReport<'a> {
    /// The runtime reports from here on. With `gap`, runs that ended before
    /// this may have gone unreported.
    Watching { gap: bool },
    /// A run of this session ended on its quota.
    Exhausted(&'a SessionRef, &'a CapacityOutcome),
    /// A turn of this session ran and ended (completed, failed, or interrupted).
    TurnEnded(&'a EndedTurn),
}

/// Runs that end on their quota, of any session of the runtime, reported as
/// they end. The runner keeps one watch on a thread of its own; what a watch
/// misses, the runner's reads of its own sessions find on the next wake.
pub trait CapacityWatch: Send {
    /// Reports until it is stopped. An error says the report broke off; it can
    /// be started again.
    fn watch(
        &mut self,
        home: &Home,
        report: &mut dyn FnMut(CapacityReport<'_>),
    ) -> Result<(), RuntimeError>;

    /// Stops the watch for good, from any thread.
    fn stopper(&self) -> Box<dyn Fn() + Send + Sync>;
}

/// What a [`PressureWatch`] reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PressureReport {
    /// The runtime reports pressure changes from here on.
    Watching,
    /// Current graded host pressure reported by the runtime.
    Reading(HostPressure),
    /// Periodic idle poll while the stream stays open without a new change,
    /// allowing the consumer to evaluate sustained duration without polling the runtime.
    Tick,
}

/// Graded host pressure reported as it changes over a standing runtime connection.
pub trait PressureWatch: Send {
    /// Reports until stopped. An error says the report broke off; it can be started again.
    fn watch(
        &mut self,
        home: &Home,
        report: &mut dyn FnMut(PressureReport),
    ) -> Result<(), RuntimeError>;

    /// Stops the watch for good, from any thread.
    fn stopper(&self) -> Box<dyn Fn() + Send + Sync>;
}

/// The record of where sessions were started, which a runtime asks before it
/// reaches one: a session elsewhere is reached there and looks gone here.
pub trait SessionPlaces: Send + Sync {
    /// The linked computer `session` is on; `None` is this one.
    fn place(
        &self,
        home: &Home,
        session: &SessionRef,
    ) -> Result<Option<SessionPlace>, RuntimeError>;
}

/// Runtime-neutral live spine and optional capability accessors.
pub trait RuntimeAdapter: CallerIdentityLookup + Send + Sync {
    fn runtime_name(&self) -> &'static str;

    /// The latest run's normalized capacity evidence, when the runtime reports it.
    fn capacity_outcome(
        &self,
        _session: &SessionRef,
    ) -> Result<Option<CapacityOutcome>, RuntimeError> {
        Ok(None)
    }

    /// Turns that ran and ended (`Completed`, `Failed`, or `Interrupted`,
    /// excluding pre-start cancellations) currently projected for `session`,
    /// used for startup/gap/outage catch-up alongside [`Self::capacity_watch`].
    fn ended_turns(&self, _session: &SessionRef) -> Result<Vec<EndedTurn>, RuntimeError> {
        Ok(Vec::new())
    }

    /// The runtime's report of runs that end on their quota, if it has one.
    fn capacity_watch(&self) -> Option<Box<dyn CapacityWatch>> {
        None
    }

    /// The runtime's standing report of host pressure changes, if it has one.
    fn pressure_watch(&self) -> Option<Box<dyn PressureWatch>> {
        None
    }

    fn cold_text_source(
        &self,
        _home: &Home,
        _env: &Env,
    ) -> Result<Box<dyn ColdTextSource>, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::ColdTextSource,
        })
    }

    fn behavioral_activity_source(
        &self,
        _home: &Home,
        _env: &Env,
    ) -> Result<Box<dyn crate::behavioral::BehavioralActivitySource>, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::BehavioralActivity,
        })
    }

    fn diagnostic(&self, operation: &str, error: &RuntimeError) -> NativeDiagnostic {
        diagnose(self.runtime_name(), operation, error, None)
    }

    /// Whether the adapter can prove a send did not reach acceptance.
    fn send_certainly_rejected(&self, _session: &SessionRef, error: &RuntimeError) -> bool {
        matches!(error, RuntimeError::Process(ProcessError::Spawn { .. }))
    }

    /// One provider snapshot read now, with a token of its own: for a command
    /// that reads readiness once, never for a start.
    fn provider_snapshot(&self, home: &Home) -> Result<ProviderSnapshot, RuntimeError>;

    /// How the runtimes of other computers know this one, for a
    /// [`SessionPlace`].
    fn environment(&self, _home: &Home) -> Result<RuntimeEnvironment, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::LinkedComputers,
        })
    }

    /// Whether a session can be started at `place` now: the runtime there
    /// answers and admits this one. Names the sign-in made there, which only
    /// that computer can know of besides this one.
    fn reach(&self, _home: &Home, _place: &SessionPlace) -> Result<String, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::LinkedComputers,
        })
    }

    /// The sign-ins at this computer's own runtime.
    fn sign_ins(&self, _home: &Home) -> Result<Vec<String>, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::LinkedComputers,
        })
    }

    /// The room this computer has for more work, as the runtime judges it.
    fn room(&self, _home: &Home) -> Result<HostRoom, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::HostRoom,
        })
    }

    /// Brings `repository` (`owner/name`) to a finished, registered project in
    /// the runtime's own folder for projects, returning `Ok(None)` when
    /// `keep_going` asks to stop before completion.
    fn ensure_project(
        &self,
        _home: &Home,
        _repository: &str,
        _keep_going: &dyn Fn() -> bool,
    ) -> Result<Option<ProjectClone>, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::ProjectClone,
        })
    }

    /// The readiness a runner keeps for this runtime, if it has any.
    fn readiness(&self) -> Option<Box<dyn Readiness>> {
        None
    }

    /// The last provider snapshot published in this process, if any.
    fn last_snapshot(&self) -> Option<Arc<ObservedSnapshot>> {
        None
    }

    fn configured_agent_runtimes(
        &self,
        _home: &Home,
        _env: &Env,
    ) -> Result<Vec<ConfiguredInstance>, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::ConfiguredRuntimes,
        })
    }

    fn selection_realization(&self, operation: SelectionOperation) -> String;

    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection;

    fn launch_scope(&self, home: &Home) -> String;

    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        existing: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError>;

    fn accepted_start(&self, request: &RuntimeStart) -> Result<bool, RuntimeError>;

    fn create_thread(
        &self,
        request: &RuntimeStart,
        files: &[TurnFile],
    ) -> Result<SessionRef, RuntimeError>;

    fn verify_start(&self, request: &RuntimeStart, thread: &Thread) -> Result<(), RuntimeError>;

    fn verify_placement(&self, request: &RuntimeStart, thread: &Thread)
    -> Result<(), RuntimeError>;

    fn verify_thread_project(
        &self,
        checkout: &Path,
        thread: &Thread,
        key: Option<&str>,
    ) -> Result<(), RuntimeError>;

    fn execution_root(
        &self,
        root: &Path,
        mode: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, RuntimeError>;

    /// [`Self::execution_root`] for each of `roots`, in their order. A runtime
    /// that answers from a listing of its projects reads it once for all.
    fn execution_roots(
        &self,
        roots: &[&Path],
        mode: ExecutionRootMode,
    ) -> Vec<Result<ExecutionRootStatus, RuntimeError>> {
        roots
            .iter()
            .map(|root| self.execution_root(root, mode))
            .collect()
    }

    fn delivery_realization(&self) -> DeliveryRealization;

    fn supports(&self, capability: Capability) -> bool;

    fn observe_send(
        &self,
        session: &SessionRef,
        text: &str,
        command_id: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError>;

    fn observe_input(
        &self,
        _session: &SessionRef,
        _text: &str,
        _now: Timestamp,
    ) -> Result<InputObservation, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::InputConsumption,
        })
    }

    fn list(&self, checkout: &Path) -> Result<Vec<Thread>, RuntimeError>;

    fn dispatch_send(
        &self,
        session: &SessionRef,
        command_id: &str,
        text: &str,
        files: &[TurnFile],
        before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError>;

    fn send(&self, session: &SessionRef, text: &str) -> Result<(), RuntimeError>;

    /// Sets what a live session runs on, its conversation kept: provider
    /// instance, model and options together. The runtime decides when it takes
    /// effect and hands the conversation over. [`RuntimeError::Refused`] says
    /// this selection cannot be set on this session; any other error leaves the
    /// session as it is and the same selection can be set again later, such as
    /// after its run ended.
    fn set_selection(
        &self,
        _session: &SessionRef,
        _selection: &AgentSelection,
    ) -> Result<(), RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().to_owned(),
            capability: Capability::ChangeSelection,
        })
    }

    /// Continues `run`, which ended on its quota, on `selection`: the session
    /// runs on `selection` from here on, and the work of that run goes on as a
    /// new run, whose turn names the input it continues. The runtime accepts it
    /// only while `run` is still the last one the session executed, so a run is
    /// continued once.
    /// Errors read as for [`Self::set_selection`].
    fn continue_run(
        &self,
        _session: &SessionRef,
        _run: &str,
        _selection: &AgentSelection,
    ) -> Result<(), RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().to_owned(),
            capability: Capability::ContinueRun,
        })
    }

    fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError>;

    /// Like [`Self::read_state`], bounded to `timeout` for caller wait budgets.
    fn read_state_within(
        &self,
        session: &SessionRef,
        _timeout: Duration,
    ) -> Result<Thread, RuntimeError> {
        self.read_state(session)
    }

    /// Best-effort runtime deep link opening `session` (`http://` or `https://`),
    /// when the runtime supplies one (`anomaly-notification`).
    fn thread_link(&self, _session: &SessionRef) -> Result<Option<String>, RuntimeError> {
        Ok(None)
    }

    /// Stable HTTPS link for `session` that satisfies `public-surface-privacy`
    /// and is safe as a Markdown destination, using an adapter-owned bounded wait.
    /// Absent, gone, unsupported, unavailable, or unsafe links yield `None`.
    /// Contract violations fail immediately and visibly at the adapter boundary.
    fn publishable_thread_link(&self, _session: &SessionRef) -> Option<String> {
        None
    }

    fn caller_identity(&self, env: &Env) -> Option<CallerIdentity> {
        self.lookup_caller(env)
    }

    fn purge_capability(&self) -> Result<&dyn crate::purge::Purge, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::Purge,
        })
    }

    fn worktree_activity(
        &self,
        _checkout: &Path,
        _worktree: &Path,
        _hint_session: Option<&SessionRef>,
    ) -> Result<WorktreeActivity, RuntimeError> {
        Err(RuntimeError::MissingCapability {
            runtime: self.runtime_name().into(),
            capability: Capability::WorktreeActivity,
        })
    }

    /// Revokes any long-lived session lease held by this adapter on shutdown.
    fn shutdown(&self) {}
}
