//! Shared configurable `RuntimeAdapter` and `RuntimeFactory` test doubles for
//! `instrukt-company` integration tests.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use instrukt_core::config::{AgentSelection, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_runner::runtime::{
    Capability, DeliveryRealization, DispatchError, ExecutionRootMode, ExecutionRootStatus,
    Presence, ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeFactory, RuntimeStart,
    SelectionOperation, SendEvidence, SessionState, Thread, ThreadLifecycle, TurnFile,
};
use tokio::sync::watch;

pub struct FakeRuntimeConfig {
    pub fixed_thread: Option<Thread>,
    pub default_state: SessionState,
    pub accepted_start: bool,
    pub supports_capabilities: bool,
    pub resolve_project_id: Option<String>,
    pub fixed_create_session: Option<String>,
    pub refuse_create: bool,
    pub thread_link: Option<String>,
}

impl Default for FakeRuntimeConfig {
    fn default() -> Self {
        Self {
            fixed_thread: None,
            default_state: SessionState::InputReady,
            accepted_start: false,
            supports_capabilities: true,
            resolve_project_id: Some("proj-1".into()),
            fixed_create_session: None,
            refuse_create: false,
            thread_link: None,
        }
    }
}

/// What a test makes of one read or send of a session; `None` leaves it to
/// the double.
type OnRead = dyn Fn(&SessionRef) -> Option<Result<Thread, RuntimeError>> + Send + Sync;
type OnSend = dyn Fn(&SessionRef) -> Option<DispatchError> + Send + Sync;

pub struct FakeRuntimeAdapter {
    pub config: FakeRuntimeConfig,
    next_id: AtomicUsize,
    pub created: Mutex<Vec<SessionRef>>,
    pub created_command_ids: Mutex<Vec<String>>,
    pub captured: Mutex<Vec<(String, Vec<TurnFile>)>>,
    pub sent: Mutex<Vec<(SessionRef, String)>>,
    pub override_thread: Mutex<Option<Thread>>,
    pub on_dispatched: Mutex<Option<watch::Sender<bool>>>,
    /// Every start T3 was asked for, as it was asked.
    pub started: Mutex<Vec<RuntimeStart>>,
    pub on_read: Mutex<Option<Arc<OnRead>>>,
    pub on_send: Mutex<Option<Arc<OnSend>>>,
}

impl FakeRuntimeAdapter {
    pub fn new(config: FakeRuntimeConfig) -> Self {
        Self {
            config,
            next_id: AtomicUsize::new(1),
            created: Mutex::new(Vec::new()),
            created_command_ids: Mutex::new(Vec::new()),
            captured: Mutex::new(Vec::new()),
            sent: Mutex::new(Vec::new()),
            override_thread: Mutex::new(None),
            on_dispatched: Mutex::new(None),
            started: Mutex::new(Vec::new()),
            on_read: Mutex::new(None),
            on_send: Mutex::new(None),
        }
    }

    fn signal_dispatched(&self) {
        if let Ok(guard) = self.on_dispatched.lock()
            && let Some(tx) = guard.as_ref()
        {
            let _ = tx.send(true);
        }
    }
}

impl CallerIdentityLookup for FakeRuntimeAdapter {
    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }

    fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
        None
    }
}

impl RuntimeAdapter for FakeRuntimeAdapter {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }

    fn provider_snapshot(&self, _: &Home) -> Result<ProviderSnapshot, RuntimeError> {
        Err(RuntimeError::Refused("stub".into()))
    }

    fn selection_realization(&self, _: SelectionOperation) -> String {
        "stub".into()
    }

    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
        selection.clone()
    }

    fn launch_scope(&self, _: &Home) -> String {
        "stub".into()
    }

    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        _: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError> {
        let mut out = request.clone();
        if let Some(project_id) = &self.config.resolve_project_id
            && let Some(native) = out.native_launch.as_mut()
        {
            native.project_id = project_id.clone();
        }
        Ok(out)
    }

    fn accepted_start(&self, _: &RuntimeStart) -> Result<bool, RuntimeError> {
        Ok(self.config.accepted_start)
    }

    fn create_thread(
        &self,
        request: &RuntimeStart,
        files: &[TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        if self.config.refuse_create {
            return Err(RuntimeError::Refused("stub".into()));
        }
        if let Ok(mut list) = self.started.lock() {
            list.push(request.clone());
        }
        if let Ok(mut list) = self.captured.lock() {
            list.push((request.brief.clone(), files.to_vec()));
        }
        let raw_id = if let Some(fixed) = &self.config.fixed_create_session {
            fixed.clone()
        } else if let Some(native) = request.native_launch.as_ref() {
            format!("t3:{}", native.thread_id)
        } else {
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            format!("t3:sess-{id}")
        };
        let session: SessionRef = raw_id
            .parse()
            .map_err(|err| RuntimeError::Refused(format!("{err}")))?;
        if let Some(native) = request.native_launch.as_ref()
            && let Ok(mut list) = self.created_command_ids.lock()
        {
            list.push(native.command_id.clone());
        }
        if let Ok(mut list) = self.created.lock() {
            list.push(session.clone());
        }
        self.signal_dispatched();
        Ok(session)
    }

    fn verify_start(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn verify_placement(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn verify_thread_project(
        &self,
        _: &Path,
        _: &Thread,
        _: Option<&str>,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn execution_root(
        &self,
        _: &Path,
        _: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, RuntimeError> {
        match &self.config.resolve_project_id {
            Some(project_id) => Ok(ExecutionRootStatus {
                project_id: Some(project_id.clone()),
                created: false,
            }),
            None => Err(RuntimeError::Refused("stub".into())),
        }
    }

    fn delivery_realization(&self) -> DeliveryRealization {
        DeliveryRealization::Queued
    }

    fn supports(&self, _: Capability) -> bool {
        self.config.supports_capabilities
    }

    fn observe_send(
        &self,
        _: &SessionRef,
        _: &str,
        _: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError> {
        Ok(SendEvidence::Unresolved)
    }

    fn list(&self, _: &Path) -> Result<Vec<Thread>, RuntimeError> {
        Ok(Vec::new())
    }

    fn dispatch_send(
        &self,
        session: &SessionRef,
        _: &str,
        message: &str,
        _: &[TurnFile],
        before_frame: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        before_frame().map_err(DispatchError::BeforeFrame)?;
        let on_send = self.on_send.lock().ok().and_then(|hook| hook.clone());
        if let Some(error) = on_send.and_then(|hook| hook(session)) {
            return Err(error);
        }
        if let Ok(mut list) = self.sent.lock() {
            list.push((session.clone(), message.to_owned()));
        }
        self.signal_dispatched();
        Ok(())
    }

    fn send(&self, _: &SessionRef, _: &str) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
        // Taken out of its lock first: one read may be held while others go on.
        let on_read = self.on_read.lock().ok().and_then(|hook| hook.clone());
        if let Some(answer) = on_read.and_then(|hook| hook(session)) {
            return answer;
        }
        if let Ok(guard) = self.override_thread.lock()
            && let Some(thread) = guard.as_ref()
        {
            return Ok(thread.clone());
        }
        if let Some(fixed) = &self.config.fixed_thread {
            return Ok(fixed.clone());
        }
        Ok(Thread {
            session: session.clone(),
            project_id: self.config.resolve_project_id.clone(),
            title: Some("Acme".into()),
            lifecycle: ThreadLifecycle::from_observation(
                self.config.default_state,
                Presence::Present,
                None,
            )
            .map_err(|err| RuntimeError::Refused(err.to_string()))?,
            branch: None,
            worktree: None,
            provider: None,
            model: None,
            interrupted: false,
            settled: false,
            settled_at: None,
            native_status: self.config.default_state.as_str().to_owned(),
            run_id: Some("run-1".to_owned()),
            recent_turns: Vec::new(),
            activity: None,
        })
    }

    fn thread_link(&self, _: &SessionRef) -> Result<Option<String>, RuntimeError> {
        Ok(self.config.thread_link.clone())
    }

    fn read_state_within(&self, session: &SessionRef, _: Duration) -> Result<Thread, RuntimeError> {
        self.read_state(session)
    }

    fn send_certainly_rejected(&self, _: &SessionRef, error: &RuntimeError) -> bool {
        matches!(error, RuntimeError::CommandPreviouslyRejected { .. })
    }
}

pub struct StubRuntimeFactory {
    pub adapter: Arc<dyn RuntimeAdapter>,
}

impl RuntimeFactory for StubRuntimeFactory {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }

    fn create(&self, _: &Env) -> Arc<dyn RuntimeAdapter> {
        Arc::clone(&self.adapter)
    }
}
