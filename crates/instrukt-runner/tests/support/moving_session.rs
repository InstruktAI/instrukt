//! One session on a runtime that takes no other provider during a run and
//! continues a run only while it is the last one, as T3 does.
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use instrukt_core::config::{AgentSelection, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::{InputId, ProviderInstanceId, RunId, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_runtime::{
    Capability, CapacityOutcome, CapacityResult, DeliveryRealization, DispatchError,
    ExecutionRootMode, ExecutionRootStatus, InputObservation, InputState, ObservedTurn, Presence,
    ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeFactory, RuntimeStart,
    SelectionOperation, SendEvidence, SessionState, Thread, ThreadLifecycle, TurnFile, TurnState,
};
use jiff::Timestamp;

use crate::input_adapter::StubAdapter;

pub(crate) struct Runtime(pub(crate) Arc<MovingSession>);

impl RuntimeFactory for Runtime {
    fn runtime_name(&self) -> &'static str {
        self.0.runtime_name()
    }
    fn create(&self, _: &Env) -> Arc<dyn RuntimeAdapter> {
        self.0.clone()
    }
}

struct Session {
    state: SessionState,
    presence: Presence,
    interrupted: bool,
    instance: String,
    model: String,
    turns: Vec<ObservedTurn>,
    quota: Option<CapacityOutcome>,
    never: Option<String>,
    asked: Vec<String>,
}

impl Session {
    fn run(&self) -> String {
        format!("run-{}", self.turns.len())
    }

    /// Begins the next run, which does the work of the last one again when it
    /// `continues` it.
    fn begin(&mut self, continues: bool) -> Result<(), RuntimeError> {
        let unreadable =
            |error: &dyn std::fmt::Display| RuntimeError::Observation(error.to_string());
        let origin = self
            .turns
            .last()
            .filter(|_| continues)
            .and_then(|last| last.continues.clone().or_else(|| last.input_id.clone()));
        let number = self.turns.len() + 1;
        self.turns.push(ObservedTurn {
            run_id: RunId::parse(&format!("run-{number}")).map_err(|e| unreadable(&e))?,
            input_id: Some(InputId::parse(&format!("input-{number}")).map_err(|e| unreadable(&e))?),
            continues: origin,
            state: TurnState::Active {
                started_at: Timestamp::UNIX_EPOCH,
            },
        });
        self.state = SessionState::Running;
        self.interrupted = false;
        self.quota = None;
        Ok(())
    }

    fn end(&mut self, state: SessionState) {
        self.state = state;
        if let Some(last) = self.turns.last_mut() {
            last.state = TurnState::Completed {
                started_at: Timestamp::UNIX_EPOCH,
                completed_at: Timestamp::UNIX_EPOCH,
            };
        }
    }

    fn runs_on(&mut self, selection: &AgentSelection) {
        self.instance = selection.instance.to_string();
        self.model.clone_from(&selection.model);
    }
}

pub(crate) struct MovingSession {
    stub: StubAdapter,
    session: Mutex<Session>,
}

impl MovingSession {
    pub(crate) fn at_work(instance: &str, model: &str) -> Self {
        let mut session = Session {
            state: SessionState::InputReady,
            presence: Presence::Present,
            interrupted: false,
            instance: instance.into(),
            model: model.into(),
            turns: Vec::new(),
            quota: None,
            never: None,
            asked: Vec::new(),
        };
        // The names of the first run are constants that parse.
        let begun = session.begin(false);
        debug_assert!(begun.is_ok());
        Self {
            stub: StubAdapter::new(SessionState::InputReady, Ok(InputState::Accepted)),
            session: Mutex::new(session),
        }
    }

    fn session(&self) -> Result<MutexGuard<'_, Session>, RuntimeError> {
        self.session
            .lock()
            .map_err(|error| RuntimeError::Observation(error.to_string()))
    }

    /// What the runtime was asked for, in order.
    pub(crate) fn asked(&self) -> anyhow::Result<Vec<String>> {
        Ok(self.session()?.asked.clone())
    }

    /// `model` can never be set on this session.
    pub(crate) fn never_takes(&self, model: &str) -> anyhow::Result<()> {
        self.session()?.never = Some(model.into());
        Ok(())
    }

    pub(crate) fn finish(&self) -> anyhow::Result<()> {
        self.session()?.end(SessionState::InputReady);
        Ok(())
    }

    pub(crate) fn interrupt(&self) -> anyhow::Result<()> {
        let mut session = self.session()?;
        session.end(SessionState::InputReady);
        session.interrupted = true;
        Ok(())
    }

    pub(crate) fn archive(&self) -> anyhow::Result<()> {
        let mut session = self.session()?;
        session.end(SessionState::Gone);
        session.presence = Presence::Archived;
        Ok(())
    }

    /// The run ends on its account's quota at `at`, available again at `back`.
    pub(crate) fn run_out(&self, at: Timestamp, back: Timestamp) -> anyhow::Result<()> {
        let mut session = self.session()?;
        session.end(SessionState::EndedFailed);
        session.quota = Some(CapacityOutcome {
            run: session.run(),
            instance: ProviderInstanceId::parse(&session.instance)?,
            model: session.model.clone(),
            at,
            result: CapacityResult::QuotaExhausted {
                resets_at: Some(back),
            },
        });
        Ok(())
    }
}

impl CallerIdentityLookup for MovingSession {
    fn lookup_caller(&self, env: &Env) -> Option<CallerIdentity> {
        self.stub.lookup_caller(env)
    }
    fn caller_variables(&self) -> &'static [&'static str] {
        self.stub.caller_variables()
    }
}

impl RuntimeAdapter for MovingSession {
    fn capacity_outcome(&self, _: &SessionRef) -> Result<Option<CapacityOutcome>, RuntimeError> {
        Ok(self.session()?.quota.clone())
    }
    fn set_selection(
        &self,
        _: &SessionRef,
        selection: &AgentSelection,
    ) -> Result<(), RuntimeError> {
        let mut session = self.session()?;
        let model = &selection.model;
        if session.never.as_ref() == Some(model) {
            session.asked.push(format!("{model} refused"));
            return Err(RuntimeError::Refused("never".into()));
        }
        if session.state == SessionState::Running && session.instance != selection.instance.as_str()
        {
            session.asked.push(format!("{model} refused"));
            return Err(RuntimeError::Failed {
                runtime: "t3".into(),
                operation: "selection change".into(),
                detail: "a run is active".into(),
            });
        }
        session.asked.push(format!("{model} set"));
        session.runs_on(selection);
        Ok(())
    }
    fn continue_run(
        &self,
        _: &SessionRef,
        run: &str,
        selection: &AgentSelection,
    ) -> Result<(), RuntimeError> {
        let mut session = self.session()?;
        if session.run() != run || session.state == SessionState::Running {
            return Err(RuntimeError::Failed {
                runtime: "t3".into(),
                operation: "continuation".into(),
                detail: "not the last run".into(),
            });
        }
        let continued = format!(
            "run {} goes on with {}",
            session.turns.len(),
            selection.model
        );
        session.asked.push(continued);
        session.runs_on(selection);
        session.begin(true)
    }
    fn send(&self, _: &SessionRef, _: &str) -> Result<(), RuntimeError> {
        let mut session = self.session()?;
        session.asked.push("a message".into());
        if session.state != SessionState::Running {
            session.begin(false)?;
        }
        Ok(())
    }
    fn observe_input(
        &self,
        _: &SessionRef,
        _: &str,
        now: Timestamp,
    ) -> Result<InputObservation, RuntimeError> {
        Ok(InputObservation {
            state: InputState::Consumed,
            reference: Some(self.session()?.run()),
            source: "moving session".into(),
            observed_at: now,
        })
    }
    fn read_state(&self, target: &SessionRef) -> Result<Thread, RuntimeError> {
        let session = self.session()?;
        Ok(Thread {
            lifecycle: ThreadLifecycle::from_observation(session.state, session.presence, None)?,
            provider: Some(session.instance.clone()),
            model: Some(session.model.clone()),
            interrupted: session.interrupted,
            run_id: Some(session.run()),
            recent_turns: session.turns.clone(),
            ..self.stub.read_state(target)?
        })
    }

    fn runtime_name(&self) -> &'static str {
        self.stub.runtime_name()
    }
    fn provider_snapshot(&self, home: &Home) -> Result<ProviderSnapshot, RuntimeError> {
        self.stub.provider_snapshot(home)
    }
    fn selection_realization(&self, operation: SelectionOperation) -> String {
        self.stub.selection_realization(operation)
    }
    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
        self.stub.native_selection(selection)
    }
    fn launch_scope(&self, home: &Home) -> String {
        self.stub.launch_scope(home)
    }
    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        existing: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError> {
        self.stub.resolve_launch(request, existing)
    }
    fn accepted_start(&self, request: &RuntimeStart) -> Result<bool, RuntimeError> {
        self.stub.accepted_start(request)
    }
    fn create_thread(
        &self,
        request: &RuntimeStart,
        files: &[TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        self.stub.create_thread(request, files)
    }
    fn verify_start(&self, request: &RuntimeStart, thread: &Thread) -> Result<(), RuntimeError> {
        self.stub.verify_start(request, thread)
    }
    fn verify_placement(
        &self,
        request: &RuntimeStart,
        thread: &Thread,
    ) -> Result<(), RuntimeError> {
        self.stub.verify_placement(request, thread)
    }
    fn verify_thread_project(
        &self,
        checkout: &Path,
        thread: &Thread,
        key: Option<&str>,
    ) -> Result<(), RuntimeError> {
        self.stub.verify_thread_project(checkout, thread, key)
    }
    fn execution_root(
        &self,
        root: &Path,
        mode: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, RuntimeError> {
        self.stub.execution_root(root, mode)
    }
    fn delivery_realization(&self) -> DeliveryRealization {
        self.stub.delivery_realization()
    }
    fn supports(&self, capability: Capability) -> bool {
        self.stub.supports(capability)
    }
    fn observe_send(
        &self,
        session: &SessionRef,
        text: &str,
        command_id: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError> {
        self.stub.observe_send(session, text, command_id)
    }
    fn list(&self, checkout: &Path) -> Result<Vec<Thread>, RuntimeError> {
        self.stub.list(checkout)
    }
    fn dispatch_send(
        &self,
        session: &SessionRef,
        command_id: &str,
        text: &str,
        files: &[TurnFile],
        before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        self.stub
            .dispatch_send(session, command_id, text, files, before_write)
    }
}
