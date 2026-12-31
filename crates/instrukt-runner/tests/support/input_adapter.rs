//! Recording runtime boundary shared by the runner input tests.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use instrukt_core::config::{AgentSelection, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_core::interfaces::CallerIdentityLookup;
use instrukt_runtime::{
    ActiveTurn, Capability, DeliveryRealization, DispatchError, ExecutionRootMode,
    ExecutionRootStatus, InputObservation, InputState, ObservedTurn, Presence, ProviderSnapshot,
    RuntimeAdapter, RuntimeStart, SelectionOperation, SendEvidence, SessionState, Thread,
    TurnState,
};
use jiff::Timestamp;

/// The runtime project of every session created here.
const PROJECT: &str = "project-1";

pub(crate) struct StubAdapter {
    pub(crate) realization: DeliveryRealization,
    pub(crate) state: Mutex<SessionState>,
    /// What reading one session establishes of its thread; `None` cannot be
    /// read. A session without an entry is present unless `state` is gone.
    pub(crate) presences: Mutex<BTreeMap<SessionRef, Option<Presence>>>,
    /// The sessions created here, each in [`PROJECT`].
    created: Mutex<BTreeSet<SessionRef>>,
    observe: Mutex<Result<InputState, ()>>,
    pub(crate) sent: Mutex<Vec<String>>,
    pub(crate) turns: Mutex<Vec<ObservedTurn>>,
    /// The turn a running thread is in, when it says which.
    pub(crate) active: Mutex<Option<ActiveTurn>>,
    /// The deep link the runtime gives for every thread.
    pub(crate) link: Mutex<Option<String>>,
    /// The state the thread is in from the second read on.
    pub(crate) after_first_read: Mutex<Option<SessionState>>,
    /// The next send lands, and its acknowledgement is lost.
    pub(crate) lose_next_acknowledgement: Mutex<bool>,
    /// The next command was rejected before.
    pub(crate) reject_next_command: Mutex<bool>,
    /// Every command sent, with its text.
    pub(crate) commands: Mutex<Vec<(String, String)>>,
}

impl StubAdapter {
    pub(crate) fn new(state: SessionState, observe: Result<InputState, ()>) -> Self {
        Self {
            realization: DeliveryRealization::Queued,
            state: Mutex::new(state),
            presences: Mutex::new(BTreeMap::new()),
            created: Mutex::new(BTreeSet::new()),
            observe: Mutex::new(observe),
            sent: Mutex::new(Vec::new()),
            turns: Mutex::new(Vec::new()),
            active: Mutex::new(None),
            link: Mutex::new(None),
            after_first_read: Mutex::new(None),
            lose_next_acknowledgement: Mutex::new(false),
            reject_next_command: Mutex::new(false),
            commands: Mutex::new(Vec::new()),
        }
    }
}

fn locked<T>(value: &Mutex<T>) -> Result<MutexGuard<'_, T>, instrukt_runtime::RuntimeError> {
    value
        .lock()
        .map_err(|error| instrukt_runtime::RuntimeError::Observation(error.to_string()))
}

impl CallerIdentityLookup for StubAdapter {
    fn lookup_caller(&self, _env: &Env) -> Option<instrukt_core::interfaces::CallerIdentity> {
        None
    }
    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }
}

impl RuntimeAdapter for StubAdapter {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn provider_snapshot(
        &self,
        _home: &Home,
    ) -> Result<ProviderSnapshot, instrukt_runtime::RuntimeError> {
        Err(instrukt_runtime::RuntimeError::Refused("unused".into()))
    }
    fn selection_realization(&self, _operation: SelectionOperation) -> String {
        String::new()
    }
    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
        selection.clone()
    }
    fn launch_scope(&self, _home: &Home) -> String {
        String::new()
    }
    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        _existing: Option<&SessionRef>,
    ) -> Result<RuntimeStart, instrukt_runtime::RuntimeError> {
        let mut resolved = request.clone();
        if let Some(native) = resolved.native_launch.as_mut() {
            native.project_id = PROJECT.into();
        }
        Ok(resolved)
    }
    fn accepted_start(
        &self,
        _request: &RuntimeStart,
    ) -> Result<bool, instrukt_runtime::RuntimeError> {
        Ok(false)
    }
    fn create_thread(
        &self,
        request: &RuntimeStart,
        _files: &[instrukt_runtime::TurnFile],
    ) -> Result<SessionRef, instrukt_runtime::RuntimeError> {
        let native = request
            .native_launch
            .as_ref()
            .ok_or_else(|| instrukt_runtime::RuntimeError::Refused("no native launch".into()))?;
        let session = SessionRef::parse(&format!("t3:{}", native.thread_id))
            .map_err(|error| instrukt_runtime::RuntimeError::Observation(error.to_string()))?;
        self.created
            .lock()
            .map_err(|error| instrukt_runtime::RuntimeError::Observation(error.to_string()))?
            .insert(session.clone());
        Ok(session)
    }
    fn verify_start(
        &self,
        _request: &RuntimeStart,
        _thread: &Thread,
    ) -> Result<(), instrukt_runtime::RuntimeError> {
        Ok(())
    }
    fn verify_placement(
        &self,
        _request: &RuntimeStart,
        _thread: &Thread,
    ) -> Result<(), instrukt_runtime::RuntimeError> {
        Ok(())
    }
    fn verify_thread_project(
        &self,
        _checkout: &Path,
        _thread: &Thread,
        _key: Option<&str>,
    ) -> Result<(), instrukt_runtime::RuntimeError> {
        Ok(())
    }
    fn execution_root(
        &self,
        _root: &Path,
        _mode: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, instrukt_runtime::RuntimeError> {
        Err(instrukt_runtime::RuntimeError::Refused("unused".into()))
    }
    fn delivery_realization(&self) -> DeliveryRealization {
        self.realization
    }
    fn supports(&self, _capability: Capability) -> bool {
        true
    }
    fn observe_send(
        &self,
        _session: &SessionRef,
        _text: &str,
        _command_id: Option<&str>,
    ) -> Result<SendEvidence, instrukt_runtime::RuntimeError> {
        Ok(SendEvidence::Unresolved)
    }
    fn observe_input(
        &self,
        session: &SessionRef,
        _text: &str,
        now: Timestamp,
    ) -> Result<InputObservation, instrukt_runtime::RuntimeError> {
        match *self
            .observe
            .lock()
            .map_err(|error| instrukt_runtime::RuntimeError::Observation(error.to_string()))?
        {
            Ok(state) => Ok(InputObservation {
                state,
                reference: Some("run-1".into()),
                source: "stub".into(),
                observed_at: now,
            }),
            Err(()) => Err(instrukt_runtime::RuntimeError::ThreadNotFound {
                thread_id: session.id.to_string(),
            }),
        }
    }
    fn thread_link(
        &self,
        _session: &SessionRef,
    ) -> Result<Option<String>, instrukt_runtime::RuntimeError> {
        Ok(locked(&self.link)?.clone())
    }
    fn list(&self, _checkout: &Path) -> Result<Vec<Thread>, instrukt_runtime::RuntimeError> {
        Ok(Vec::new())
    }
    fn dispatch_send(
        &self,
        _session: &SessionRef,
        command_id: &str,
        text: &str,
        _files: &[instrukt_runtime::TurnFile],
        before_write: &mut (dyn FnMut() -> Result<(), instrukt_runtime::RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        before_write().map_err(DispatchError::BeforeWrite)?;
        locked(&self.commands)
            .map_err(DispatchError::AfterFrame)?
            .push((command_id.to_owned(), text.to_owned()));
        if std::mem::take(
            &mut *locked(&self.reject_next_command).map_err(DispatchError::AfterFrame)?,
        ) {
            return Err(DispatchError::AfterFrame(
                instrukt_runtime::RuntimeError::CommandPreviouslyRejected {
                    command_id: command_id.to_owned(),
                    detail: "stub".into(),
                },
            ));
        }
        Ok(())
    }
    fn send(
        &self,
        _session: &SessionRef,
        text: &str,
    ) -> Result<(), instrukt_runtime::RuntimeError> {
        locked(&self.sent)?.push(text.to_owned());
        if std::mem::take(&mut *locked(&self.lose_next_acknowledgement)?) {
            return Err(instrukt_runtime::RuntimeError::Observation(
                "the acknowledgement was lost".into(),
            ));
        }
        Ok(())
    }
    fn read_state(&self, session: &SessionRef) -> Result<Thread, instrukt_runtime::RuntimeError> {
        let own = locked(&self.presences)?.get(session).copied();
        let state = {
            let mut current = locked(&self.state)?;
            let seen = *current;
            if let Some(next) = locked(&self.after_first_read)?.take() {
                *current = next;
            }
            seen
        };
        let presence = match own {
            Some(answer) => answer.ok_or_else(|| {
                instrukt_runtime::RuntimeError::Observation("the runtime is down".into())
            })?,
            None if state == SessionState::Gone => Presence::Absent,
            None => Presence::Present,
        };
        // An archived thread's session is gone just as an absent one's is.
        let state = match presence {
            Presence::Present => state,
            Presence::Archived | Presence::Absent => SessionState::Gone,
        };
        let turns = locked(&self.turns)?.clone();
        let active = turns
            .iter()
            .find(|turn| matches!(turn.state, TurnState::Active { .. }));
        let created = self
            .created
            .lock()
            .map_err(|error| instrukt_runtime::RuntimeError::Observation(error.to_string()))?
            .contains(session);
        Ok(Thread {
            session: session.clone(),
            project_id: created.then(|| PROJECT.into()),
            title: None,
            lifecycle: instrukt_runtime::ThreadLifecycle::from_observation(
                state,
                presence,
                locked(&self.active)?.clone(),
            )?,
            branch: None,
            worktree: None,
            provider: None,
            model: None,
            interrupted: false,
            settled: false,
            settled_at: None,
            native_status: String::new(),
            run_id: active.map(|turn| turn.run_id.to_string()),
            activity: None,
            recent_turns: turns,
        })
    }
}
