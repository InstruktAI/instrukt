//! Concrete T3 runtime adapter: live RPC/CLI/HTTP spine with zero live `statev2.sqlite` reads,
//! plus strictly isolated non-live `ColdTextSource` (`history`) and `Purge` (`thread-retention`).
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{AgentSelection, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup, ConfiguredInstance};
use instrukt_core::process::{Invocation, ProcessError};
use instrukt_runtime::DispatchError::BeforeFrame;
use instrukt_runtime::cold_text::ColdTextSource;
use instrukt_runtime::{
    Capability, DeliveryRealization, DispatchError, ExecutionRootCause, ExecutionRootMode,
    ExecutionRootStatus, HostRoom, InputObservation, NativeActivity, NativeCause, NativeDiagnostic,
    ObservedSnapshot, Presence, ProviderSnapshot, RUNTIME_COMMAND_TIMEOUT, Readiness,
    RuntimeAdapter, RuntimeEnvironment, RuntimeError, RuntimeStart, SelectionOperation,
    SendEvidence, SessionPlace, SessionPlaces, SessionState, Thread, WorktreeActivity, diagnose,
};
use serde::Deserialize;

use crate::_projection::{self, ThreadStatus};
use crate::_t3_readiness::{
    Access, Issuing, Linked, Links, LiveProject, ReadTokenLease, SharedSnapshot,
    new_shared_snapshot, read_shared_snapshot,
};

const ONE_SHOT_READ_TIMEOUT: Duration = Duration::from_secs(5);
const LONG_LIVED_READ_TIMEOUT: Duration = Duration::from_secs(10);

pub struct T3 {
    timeout: Duration,
    pub(crate) env: Env,
    issuing: Issuing,
    read_lease: Option<Arc<ReadTokenLease>>,
    last_snapshot: SharedSnapshot,
    elsewhere: Elsewhere,
}

/// How an adapter reaches sessions on linked computers: the record of which
/// session is where, and the sign-ins there. Without a record every session
/// is on this computer.
#[derive(Clone, Default)]
pub(crate) struct Elsewhere {
    places: Option<Arc<dyn SessionPlaces>>,
    links: Arc<Links>,
}

impl Elsewhere {
    pub(crate) fn recorded_by(places: Arc<dyn SessionPlaces>) -> Self {
        Self {
            places: Some(places),
            links: Arc::default(),
        }
    }
}

impl Default for T3 {
    fn default() -> Self {
        Self::with_env(Env::from_process())
    }
}

impl T3 {
    /// One-shot T3 adapter (bounded per-call tokens, no held read lease).
    pub fn with_env(env: Env) -> Self {
        Self::with_env_and_snapshot(env, new_shared_snapshot())
    }

    pub(crate) fn with_env_and_snapshot(env: Env, last_snapshot: SharedSnapshot) -> Self {
        Self {
            timeout: RUNTIME_COMMAND_TIMEOUT,
            env,
            issuing: Issuing::default(),
            read_lease: None,
            last_snapshot,
            elsewhere: Elsewhere::default(),
        }
    }

    /// Long-lived T3 adapter for daemon loops (`instrukt run`), reusing a shared `ReadTokenLease`.
    pub fn long_lived(env: Env) -> Self {
        let issuing = Issuing::default();
        let lease = Arc::new(ReadTokenLease::new(issuing.clone()));
        Self::leased(env, issuing, lease, new_shared_snapshot())
    }

    pub(crate) fn leased(
        env: Env,
        issuing: Issuing,
        lease: Arc<ReadTokenLease>,
        last_snapshot: SharedSnapshot,
    ) -> Self {
        Self {
            timeout: RUNTIME_COMMAND_TIMEOUT,
            env,
            issuing,
            read_lease: Some(lease),
            last_snapshot,
            elsewhere: Elsewhere::default(),
        }
    }

    pub(crate) fn reaching(mut self, elsewhere: Elsewhere) -> Self {
        self.elsewhere = elsewhere;
        self
    }

    /// Where the record says `session` is, when that is not this computer.
    fn place(&self, session: &SessionRef) -> Result<Option<SessionPlace>, RuntimeError> {
        let Some(places) = &self.elsewhere.places else {
            return Ok(None);
        };
        let home = Home::from_config_env(&self.env)
            .map_err(|error| failure("session place", error.to_string()))?;
        places.place(&home, session)
    }

    /// The server of `place`, or none for this computer's own.
    fn linked(
        &self,
        home: &Home,
        place: Option<&SessionPlace>,
    ) -> Result<Option<Arc<Linked>>, RuntimeError> {
        place
            .map(|place| {
                self.elsewhere
                    .links
                    .open(self.access(home, None), &place.environment)
            })
            .transpose()
    }

    fn linked_of(
        &self,
        home: &Home,
        session: &SessionRef,
    ) -> Result<Option<Arc<Linked>>, RuntimeError> {
        self.linked(home, self.place(session)?.as_ref())
    }

    pub(crate) fn access<'a>(
        &'a self,
        home: &'a Home,
        linked: Option<&'a Arc<Linked>>,
    ) -> Access<'a> {
        Access {
            home,
            env: &self.env,
            issuing: &self.issuing,
            linked,
        }
    }

    pub(crate) fn default_read_timeout(&self) -> Duration {
        if self.read_lease.is_some() {
            LONG_LIVED_READ_TIMEOUT
        } else {
            ONE_SHOT_READ_TIMEOUT
        }
    }

    pub(crate) fn read_lease(&self) -> Option<&ReadTokenLease> {
        self.read_lease.as_deref()
    }

    pub(crate) fn operation_home(&self) -> Result<Home, RuntimeError> {
        let user_home = self
            .env
            .get("HOME")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| failure("launch", "machine home unavailable"))?;
        Ok(Home::at_user_home(user_home.into()))
    }

    fn live_projects(&self, home: &Home) -> Result<Vec<LiveProject>, ExecutionRootCause> {
        crate::_t3_readiness::live_projects(home, &self.env, self.read_lease())
    }

    /// Asks T3 for a project rooted at `root`; whether it took the request.
    /// Its listing afterwards tells whether the project is there.
    fn add_project(&self, root: &Path) -> Result<bool, RuntimeError> {
        let instrukt_home = Home::from_config_env(&self.env)
            .map_err(|error| failure("project add", error.to_string()))?;
        let title = project_title(root, &instrukt_home);
        let root_text = root.to_string_lossy();
        let mut args = vec!["project", "add"];
        if let Some(title) = title.as_deref() {
            args.extend(["--title", title]);
        }
        args.extend(["--", root_text.as_ref()]);
        Ok(self.call(&args, None).is_ok())
    }

    pub(crate) fn call_cli(
        &self,
        args: &[&str],
        input: Option<&str>,
    ) -> Result<String, RuntimeError> {
        self.call(args, input)
    }

    fn call(&self, args: &[&str], input: Option<&str>) -> Result<String, RuntimeError> {
        self.call_within(args, input, self.timeout)
    }

    fn call_within(
        &self,
        args: &[&str],
        input: Option<&str>,
        timeout: Duration,
    ) -> Result<String, RuntimeError> {
        let mut invocation = Invocation::program("t3", args);
        if let Some(input) = input {
            invocation = invocation.input(input.as_bytes());
        }
        let result = invocation.run(timeout)?;
        if !result.success {
            return Err(failure(
                args.get(1).copied().unwrap_or("thread"),
                result.stderr,
            ));
        }
        Ok(result.stdout)
    }

    fn fetch_projection(
        &self,
        session: &SessionRef,
        timeout: Duration,
    ) -> Result<serde_json::Value, RuntimeError> {
        if session.runtime.as_str() != "t3" {
            return Err(RuntimeError::UnknownRuntime(session.runtime.to_string()));
        }
        let home = self.operation_home()?;
        let linked = self.linked_of(&home, session)?;
        crate::_t3_readiness::get_thread_projection(
            self.access(&home, linked.as_ref()),
            self.read_lease.as_deref(),
            session.id.as_str(),
            timeout,
        )
    }

    fn open_read_session(
        &self,
        session: &SessionRef,
        timeout: Duration,
    ) -> Result<crate::_t3_readiness::ReadSession<'_>, RuntimeError> {
        if session.runtime.as_str() != "t3" {
            return Err(RuntimeError::UnknownRuntime(session.runtime.to_string()));
        }
        let home = self.operation_home()?;
        let linked = self.linked_of(&home, session)?;
        crate::_t3_readiness::ReadSession::open(
            self.access(&home, linked.as_ref()),
            self.read_lease.as_deref(),
            timeout,
        )
    }

    fn show(&self, session: &SessionRef, limit: usize) -> Result<Shown, RuntimeError> {
        self.show_within(session, limit, self.timeout)
            .map_err(ShowError::into_runtime)
    }

    fn show_within(
        &self,
        session: &SessionRef,
        limit: usize,
        timeout: Duration,
    ) -> Result<Shown, ShowError> {
        if session.runtime.as_str() != "t3" {
            return Err(ShowError::Unavailable(RuntimeError::UnknownRuntime(
                session.runtime.to_string(),
            )));
        }
        let result = self.call_within(
            &[
                "thread",
                "show",
                "--json",
                "--messages",
                &limit.to_string(),
                "--",
                session.id.as_str(),
            ],
            None,
            timeout,
        );
        parse_show_outcome(result, session.id.as_str())
    }

    fn create_thread_inner(
        &self,
        request: &RuntimeStart,
        files: &[instrukt_runtime::TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        let launch = request
            .native_launch
            .as_ref()
            .ok_or_else(|| failure("launch", "missing captured native identity"))?;
        let modes = request
            .launch_modes
            .as_ref()
            .ok_or_else(|| failure("launch", "missing captured modes"))?;
        let selection = request
            .selection
            .as_ref()
            .ok_or_else(|| failure("launch", "missing provider/model selection"))?;
        let workspace = match (&request.worktree, &launch.existing_worktree) {
            (Some(worktree), Some(path)) => {
                serde_json::json!({"type":"existing_worktree", "worktreePath":path, "branch":worktree.branch})
            }
            (Some(worktree), None) => {
                serde_json::json!({"type":"worktree", "baseRef":worktree.from, "branch":worktree.branch})
            }
            (None, Some(path)) => {
                let branch = instrukt_core::git::run(path, ["branch", "--show-current"])
                    .map_err(|e| failure("launch", e.to_string()))?;
                let branch = branch.trim();
                if branch.is_empty() {
                    return Err(failure(
                        "launch",
                        format!(
                            "existing worktree {} has no checked-out branch",
                            path.display()
                        ),
                    ));
                }
                serde_json::json!({"type":"existing_worktree","worktreePath":path,"branch":branch})
            }
            (None, None) => serde_json::json!({"type":"root"}),
        };
        let home = self.operation_home()?;
        let linked = self.linked(&home, request.place.as_ref())?;
        let value = crate::_t3_readiness::launch(
            self.access(&home, linked.as_ref()),
            serde_json::json!({
                "commandId": launch.command_id,
                "threadId": launch.thread_id,
                "projectId": launch.project_id,
                "title": request.title,
                "generateTitle": false,
                "creationSource": "mcp",
                "modelSelection": crate::_t3_options::model_selection(selection),
                "runtimeMode": modes.runtime,
                "interactionMode": modes.interaction,
                "workspaceStrategy": workspace,
                "initialMessage": {"messageId": launch.command_id, "text": request.brief, "attachments": []}
            }),
            files,
        )?;
        if value["threadId"].as_str() != Some(&launch.thread_id)
            || value
                .pointer("/projection/thread/projectId")
                .and_then(serde_json::Value::as_str)
                != Some(&launch.project_id)
        {
            return Err(failure(
                "launch",
                "native launch identity/project differs from captured request",
            ));
        }
        SessionRef::parse(&format!("t3:{}", launch.thread_id))
            .map_err(|e| failure("launch", e.to_string()))
    }
}

impl CallerIdentityLookup for T3 {
    fn lookup_caller(&self, env: &Env) -> Option<CallerIdentity> {
        let id = env.get("T3CODE_THREAD_ID")?;
        Some(CallerIdentity {
            session: SessionRef::parse(&format!("t3:{id}")).ok()?,
            agent: None,
        })
    }

    fn caller_variables(&self) -> &'static [&'static str] {
        &["T3CODE_THREAD_ID"]
    }
}

impl RuntimeAdapter for T3 {
    fn capacity_outcome(
        &self,
        session: &SessionRef,
    ) -> Result<Option<instrukt_runtime::CapacityOutcome>, RuntimeError> {
        let value = self.fetch_projection(session, self.default_read_timeout())?;
        crate::_t3_capacity::outcome(value, session)
    }

    fn capacity_watch(&self) -> Option<Box<dyn instrukt_runtime::CapacityWatch>> {
        Some(Box::new(crate::_t3_capacity_watch::Watch::new(
            self.env.clone(),
            self.issuing.clone(),
        )))
    }

    fn pressure_watch(&self) -> Option<Box<dyn instrukt_runtime::PressureWatch>> {
        Some(Box::new(crate::_t3_room::Watch::new(
            self.env.clone(),
            self.issuing.clone(),
        )))
    }

    fn runtime_name(&self) -> &'static str {
        crate::T3_DECLARATION.name
    }

    fn diagnostic(&self, operation: &str, error: &RuntimeError) -> NativeDiagnostic {
        let native = match error {
            RuntimeError::Failed { detail, .. } => crate::_t3_diagnostics::cause(detail),
            _ => None,
        };
        diagnose("t3", operation, error, native)
    }

    fn send_certainly_rejected(&self, session: &SessionRef, error: &RuntimeError) -> bool {
        match error {
            RuntimeError::Process(ProcessError::Spawn { .. })
            | RuntimeError::ExecutionRootUnavailable { .. }
            | RuntimeError::ThreadMisplaced { .. }
            | RuntimeError::CommandPreviouslyRejected { .. }
            | RuntimeError::Refused(_) => true,
            RuntimeError::Failed {
                operation, detail, ..
            } if operation == "send" => {
                let line = detail.lines().next().unwrap_or_default().trim();
                line == format!("Thread {} is no longer available.", session.id)
                    || matches!(
                        crate::_t3_diagnostics::cause(line),
                        Some(NativeCause::ServerNotRunning)
                    )
                    || line
                        .strip_prefix("Could not reach the T3 Code server at ")
                        .and_then(|rest| rest.split_once(". "))
                        .is_some_and(|(_, reason)| reason.starts_with("connect ECONNREFUSED "))
            }
            _ => false,
        }
    }

    fn cold_text_source(
        &self,
        home: &Home,
        env: &Env,
    ) -> Result<Box<dyn ColdTextSource>, RuntimeError> {
        Ok(Box::new(crate::_t3_conversations::T3Conversations::new(
            home, env,
        )))
    }

    fn behavioral_activity_source(
        &self,
        home: &Home,
        env: &Env,
    ) -> Result<Box<dyn instrukt_runtime::behavioral::BehavioralActivitySource>, RuntimeError> {
        Ok(Box::new(crate::_t3_behavioral::T3BehavioralActivity::new(
            home, env,
        )))
    }

    fn provider_snapshot(&self, home: &Home) -> Result<ProviderSnapshot, RuntimeError> {
        crate::_t3_readiness::snapshot(home, &self.env, self.read_lease())
    }

    fn environment(&self, home: &Home) -> Result<RuntimeEnvironment, RuntimeError> {
        crate::_t3_readiness::environment(self.access(home, None))
    }

    fn room(&self, home: &Home) -> Result<HostRoom, RuntimeError> {
        crate::_t3_room::read(self.access(home, None))
    }

    fn ensure_project(
        &self,
        home: &Home,
        repository: &str,
        keep_going: &dyn Fn() -> bool,
    ) -> Result<Option<instrukt_runtime::ProjectClone>, RuntimeError> {
        crate::_t3_clone::ensure(self, self.access(home, None), repository, keep_going)
    }

    fn reach(&self, home: &Home, place: &SessionPlace) -> Result<String, RuntimeError> {
        let linked = self
            .linked(home, Some(place))?
            .ok_or_else(|| failure("sign-in", "no linked computer was named"))?;
        crate::_t3_readiness::environment(self.access(home, Some(&linked)))?;
        Ok(linked.sign_in.clone())
    }

    fn sign_ins(&self, home: &Home) -> Result<Vec<String>, RuntimeError> {
        crate::_t3_readiness::sign_ins(self.access(home, None))
    }

    fn readiness(&self) -> Option<Box<dyn Readiness>> {
        let lease = self
            .read_lease
            .clone()
            .unwrap_or_else(|| Arc::new(ReadTokenLease::for_readiness(self.issuing.clone())));
        Some(Box::new(crate::_t3_readiness::Readiness::new(
            self.env.clone(),
            lease,
            Arc::clone(&self.last_snapshot),
        )))
    }

    fn last_snapshot(&self) -> Option<Arc<ObservedSnapshot>> {
        read_shared_snapshot(&self.last_snapshot)
    }

    fn configured_agent_runtimes(
        &self,
        home: &Home,
        env: &Env,
    ) -> Result<Vec<ConfiguredInstance>, RuntimeError> {
        crate::_t3_readiness::configured(home, env, self.read_lease())
    }

    fn launch_scope(&self, home: &Home) -> String {
        crate::_t3_home::T3Home::discover(home, &self.env)
            .database()
            .to_string_lossy()
            .into_owned()
    }

    fn accepted_start(&self, request: &RuntimeStart) -> Result<bool, RuntimeError> {
        let launch = request
            .native_launch
            .as_ref()
            .ok_or_else(|| failure("launch", "missing native identity"))?;
        let home = self.operation_home()?;
        let linked = self.linked(&home, request.place.as_ref())?;
        match crate::_t3_readiness::get_thread_projection(
            self.access(&home, linked.as_ref()),
            self.read_lease.as_deref(),
            &launch.thread_id,
            self.default_read_timeout(),
        ) {
            Ok(projection) => {
                _projection::verify_thread_exists(projection, &launch.thread_id)?;
                Ok(true)
            }
            Err(RuntimeError::ThreadNotFound { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        existing: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError> {
        let home = self.operation_home()?;
        let linked = self.linked(&home, request.place.as_ref())?;
        let access = self.access(&home, linked.as_ref());
        match crate::_t3_readiness::resolve_launch(access, request, existing) {
            Err(RuntimeError::ExecutionRootUnavailable {
                cause: ExecutionRootCause::Missing,
                ..
            }) if existing.is_none() && request.place.is_none() => {
                let project = self
                    .execution_root(&request.checkout, ExecutionRootMode::Ensure)?
                    .project_id
                    .ok_or_else(|| RuntimeError::ExecutionRootUnavailable {
                        checkout: request.checkout.clone(),
                        cause: ExecutionRootCause::AdditionRefused,
                    })?;
                let mut registered = request.clone();
                if let Some(launch) = registered.native_launch.as_mut() {
                    launch.project_id = project;
                }
                crate::_t3_readiness::resolve_launch(access, &registered, existing)
            }
            result => result,
        }
    }

    fn selection_realization(&self, operation: SelectionOperation) -> String {
        match operation {
            SelectionOperation::ThreadStart => "T3 native launch receives the selected provider/model with its translated native effort/options and captured native modes.".into(),
            SelectionOperation::NativeDelegation => "T3 native delegation receives provider instance/model and translated harness options where the native operation supports them.".into(),
        }
    }

    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
        crate::_t3_options::native(selection)
    }

    fn create_thread(
        &self,
        request: &RuntimeStart,
        files: &[instrukt_runtime::TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        self.create_thread_inner(request, files)
    }

    fn verify_start(&self, request: &RuntimeStart, thread: &Thread) -> Result<(), RuntimeError> {
        verify_request(request, thread)?;
        self.verify_thread_project(&request.checkout, thread, Some(&request.key))
    }

    fn verify_placement(
        &self,
        request: &RuntimeStart,
        thread: &Thread,
    ) -> Result<(), RuntimeError> {
        self.verify_thread_project(&request.checkout, thread, Some(&request.key))?;
        verify_placement(request, thread)
    }

    fn verify_thread_project(
        &self,
        checkout: &Path,
        thread: &Thread,
        key: Option<&str>,
    ) -> Result<(), RuntimeError> {
        let Some(observed) = thread.project_id.as_deref() else {
            return Err(RuntimeError::ProjectUnverified {
                key: key.unwrap_or_default().into(),
                session: thread.session.clone(),
            });
        };
        let exact = match self.place(&thread.session)? {
            Some(place) => Some(place.project),
            None => crate::_t3_readiness::exact_project_id(
                &self.operation_home()?,
                &self.env,
                self.read_lease(),
                checkout,
            )?,
        };
        if exact.as_deref() == Some(observed) {
            return Ok(());
        }
        Err(RuntimeError::ThreadMisplaced {
            key: key.map(str::to_owned),
            session: thread.session.clone(),
            checkout: checkout.to_path_buf(),
            idle: matches!(
                thread.state(),
                SessionState::InputReady | SessionState::EndedFailed
            ),
        })
    }

    fn execution_root(
        &self,
        root: &Path,
        mode: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, RuntimeError> {
        let home = self.operation_home()?;
        let found = listed_root(&self.live_projects(&home), root)?;
        if found.project_id.is_some() || mode == ExecutionRootMode::Check {
            return Ok(found);
        }
        let created = self.add_project(root)?;
        added_root(&self.live_projects(&home), root, created)
    }

    fn execution_roots(
        &self,
        roots: &[&Path],
        mode: ExecutionRootMode,
    ) -> Vec<Result<ExecutionRootStatus, RuntimeError>> {
        let Ok(home) = self.operation_home() else {
            // Each root's answer names the failure.
            return roots
                .iter()
                .map(|root| self.execution_root(root, mode))
                .collect();
        };
        let projects = self.live_projects(&home);
        let mut answers: Vec<_> = roots
            .iter()
            .map(|root| listed_root(&projects, root))
            .collect();
        if mode == ExecutionRootMode::Check {
            return answers;
        }
        let added: Vec<_> = roots
            .iter()
            .zip(&mut answers)
            .filter(|(_, answer)| matches!(answer, Ok(found) if found.project_id.is_none()))
            .map(|(root, answer)| (root, answer, self.add_project(root)))
            .collect();
        if !added.is_empty() {
            let projects = self.live_projects(&home);
            for (root, answer, created) in added {
                *answer = created.and_then(|created| added_root(&projects, root, created));
            }
        }
        answers
    }

    fn delivery_realization(&self) -> DeliveryRealization {
        DeliveryRealization::Queued
    }

    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::Purge => crate::T3_DECLARATION.purges_threads,
            Capability::ColdTextSource => crate::T3_DECLARATION.cold_text_source,
            Capability::AttachWorktree => crate::T3_DECLARATION.worktree_attach,
            Capability::CreateWorktree
            | Capability::AgentSelection
            | Capability::InputConsumption
            | Capability::ConfiguredRuntimes
            | Capability::WorktreeActivity
            | Capability::BehavioralActivity
            | Capability::ChangeSelection
            | Capability::ContinueRun
            | Capability::LinkedComputers
            | Capability::HostRoom
            | Capability::ProjectClone => true,
        }
    }

    fn observe_send(
        &self,
        session: &SessionRef,
        text: &str,
        command_id: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError> {
        const MAX_SPLIT_SNAPSHOT_ATTEMPTS: usize = 3;
        let reader = self.open_read_session(session, self.default_read_timeout())?;
        for attempt in 0..MAX_SPLIT_SNAPSHOT_ATTEMPTS {
            let projection = match reader.get_thread_projection(session.id.as_str()) {
                Ok(projection) => projection,
                Err(RuntimeError::ThreadNotFound { .. }) => {
                    return Ok(SendEvidence::Presence(Presence::Absent));
                }
                Err(error) => return Err(error),
            };
            match _projection::decode_send_from_projection(projection, session, text, command_id)? {
                _projection::SendRead::Decided(evidence) => return Ok(evidence),
                _projection::SendRead::NeedsShell(pending) => {
                    let family = reader.get_thread_family(session.id.as_str())?;
                    match pending.into_send_evidence_with_family(family) {
                        Ok(evidence) => return Ok(evidence),
                        Err(_projection::FamilyJoinError::SplitSnapshot(err))
                            if attempt + 1 < MAX_SPLIT_SNAPSHOT_ATTEMPTS && reader.has_budget() =>
                        {
                            tracing::debug!(
                                event = "t3_split_snapshot_reread",
                                operation = "observe_send",
                                attempt = attempt + 1,
                                session = %session,
                                %err,
                            );
                            continue;
                        }
                        Err(err) => return Err(err.into_runtime_error()),
                    }
                }
            }
        }
        unreachable!("split-snapshot loop returns on the final attempt")
    }

    fn observe_input(
        &self,
        session: &SessionRef,
        text: &str,
        now: jiff::Timestamp,
    ) -> Result<InputObservation, RuntimeError> {
        let projection = self.fetch_projection(session, self.default_read_timeout())?;
        _projection::decode_input_observation(projection, session, text, now)
    }

    fn list(&self, checkout: &Path) -> Result<Vec<Thread>, RuntimeError> {
        let out = self.call(
            &[
                "thread",
                "list",
                "--project",
                &checkout.to_string_lossy(),
                "--json",
            ],
            None,
        )?;
        let threads: Vec<NativeThread> =
            serde_json::from_str(&out).map_err(|e| failure("list", e.to_string()))?;
        threads.into_iter().map(NativeThread::decode).collect()
    }

    fn dispatch_send(
        &self,
        session: &SessionRef,
        command_id: &str,
        text: &str,
        files: &[instrukt_runtime::TurnFile],
        before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        if session.runtime.as_str() != "t3" {
            return Err(BeforeFrame(RuntimeError::UnknownRuntime(
                session.runtime.to_string(),
            )));
        }
        let home = self.operation_home().map_err(BeforeFrame)?;
        let linked = self.linked_of(&home, session).map_err(BeforeFrame)?;
        crate::_t3_readiness::dispatch(
            self.access(&home, linked.as_ref()),
            "instrukt-conversation-send",
            "send",
            serde_json::json!({
                "type": "message.dispatch",
                "commandId": command_id,
                "threadId": session.id,
                "messageId": command_id,
                "text": text,
                "createdBy": "agent",
                "creationSource": "mcp",
                "attachments": [],
                "dispatchMode": {"type": "queue_after_active"}
            }),
            files,
            before_write,
        )
    }

    fn send(&self, session: &SessionRef, text: &str) -> Result<(), RuntimeError> {
        if session.runtime.as_str() != "t3" {
            return Err(RuntimeError::UnknownRuntime(session.runtime.to_string()));
        }
        // The command line knows this computer's threads only.
        if self.place(session)?.is_some() {
            let command_id = instrukt_core::machine::random_hex(16)
                .map_err(|e| failure("send", e.to_string()))?;
            return self
                .dispatch_send(session, &command_id, text, &[], &mut || Ok(()))
                .map_err(DispatchError::into_inner);
        }
        self.call(
            &["thread", "send", "--", session.id.as_str(), "-"],
            Some(text),
        )?;
        Ok(())
    }

    fn set_selection(
        &self,
        session: &SessionRef,
        selection: &AgentSelection,
    ) -> Result<(), RuntimeError> {
        if session.runtime.as_str() != "t3" {
            return Err(RuntimeError::UnknownRuntime(session.runtime.to_string()));
        }
        let home = self.operation_home()?;
        let linked = self.linked_of(&home, session)?;
        let access = self.access(&home, linked.as_ref());
        crate::_t3_readiness::admit_selection(access, selection)?;
        // T3 answers a repeated command ID with its first outcome, a refusal
        // included, so every attempt is a command of its own.
        let command_id = instrukt_core::machine::random_hex(16)
            .map_err(|e| failure("selection change", e.to_string()))?;
        crate::_t3_readiness::dispatch(
            access,
            "instrukt-selection-change",
            "selection change",
            serde_json::json!({
                "type": "thread.model-selection.set",
                "commandId": command_id,
                "threadId": session.id,
                "modelSelection": crate::_t3_options::model_selection(selection),
            }),
            &[],
            &mut || Ok(()),
        )
        .map_err(DispatchError::into_inner)
    }

    fn continue_run(
        &self,
        session: &SessionRef,
        run: &str,
        selection: &AgentSelection,
    ) -> Result<(), RuntimeError> {
        if session.runtime.as_str() != "t3" {
            return Err(RuntimeError::UnknownRuntime(session.runtime.to_string()));
        }
        let home = self.operation_home()?;
        let linked = self.linked_of(&home, session)?;
        let access = self.access(&home, linked.as_ref());
        crate::_t3_readiness::admit_selection(access, selection)?;
        let command_id = instrukt_core::machine::random_hex(16)
            .map_err(|e| failure("run continuation", e.to_string()))?;
        // T3 writes what the agent reads itself, so `text` stays empty.
        crate::_t3_readiness::dispatch(
            access,
            "instrukt-run-continuation",
            "run continuation",
            serde_json::json!({
                "type": "message.dispatch",
                "commandId": command_id,
                "threadId": session.id,
                "messageId": command_id,
                "text": "",
                "createdBy": "agent",
                "creationSource": "mcp",
                "attachments": [],
                "modelSelection": crate::_t3_options::model_selection(selection),
                "manualContinuationOfRunId": run,
                "dispatchMode": {"type": "start_immediately"}
            }),
            &[],
            &mut || Ok(()),
        )
        .map_err(DispatchError::into_inner)
    }

    fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
        self.read_state_within(session, self.default_read_timeout())
    }

    fn read_state_within(
        &self,
        session: &SessionRef,
        timeout: Duration,
    ) -> Result<Thread, RuntimeError> {
        const MAX_SPLIT_SNAPSHOT_ATTEMPTS: usize = 3;
        let reader = self.open_read_session(session, timeout)?;
        for attempt in 0..MAX_SPLIT_SNAPSHOT_ATTEMPTS {
            let projection = match reader.get_thread_projection(session.id.as_str()) {
                Ok(projection) => projection,
                Err(RuntimeError::ThreadNotFound { .. }) => {
                    return Ok(Thread {
                        session: session.clone(),
                        project_id: None,
                        title: None,
                        lifecycle: instrukt_runtime::ThreadLifecycle::Absent,
                        branch: None,
                        worktree: None,
                        provider: None,
                        model: None,
                        interrupted: false,
                        settled: false,
                        settled_at: None,
                        native_status: "gone".into(),
                        run_id: None,
                        recent_turns: Vec::new(),
                        activity: None,
                    });
                }
                Err(error) => return Err(error),
            };
            match _projection::decode_projection(projection, session)? {
                _projection::ProjectionRead::NonPresent(thread) => return Ok(thread),
                _projection::ProjectionRead::Present(present) => {
                    let family = reader.get_thread_family(session.id.as_str())?;
                    match present.into_thread_with_family(family) {
                        Ok(thread) => return Ok(thread),
                        Err(_projection::FamilyJoinError::SplitSnapshot(err))
                            if attempt + 1 < MAX_SPLIT_SNAPSHOT_ATTEMPTS && reader.has_budget() =>
                        {
                            tracing::debug!(
                                event = "t3_split_snapshot_reread",
                                operation = "read_state",
                                attempt = attempt + 1,
                                session = %session,
                                %err,
                            );
                            continue;
                        }
                        Err(err) => return Err(err.into_runtime_error()),
                    }
                }
            }
        }
        unreachable!("split-snapshot loop returns on the final attempt")
    }

    fn thread_link(&self, session: &SessionRef) -> Result<Option<String>, RuntimeError> {
        // The command line knows this computer's threads only.
        if self.place(session)?.is_some() {
            return Ok(None);
        }
        let shown = self.show(session, 0)?;
        Ok(extract_http_link(&shown.thread.details))
    }

    fn publishable_thread_link(&self, session: &SessionRef) -> Option<String> {
        if !matches!(self.place(session), Ok(None)) {
            return None;
        }
        match decide_publishable_link(
            self.show_within(session, 0, self.default_read_timeout()),
            session.id.as_str(),
        ) {
            PublishableLinkDecision::Resolved(link) => link,
            PublishableLinkDecision::ContractViolation(err) => {
                let diagnostic = self.diagnostic("publishable_thread_link", &err);
                tracing::error!(
                    event = "t3_publishable_thread_link_contract_violation",
                    %diagnostic,
                    "t3 thread show violated the observation contract during publishable link lookup"
                );
                None
            }
        }
    }

    fn purge_capability(&self) -> Result<&dyn instrukt_runtime::purge::Purge, RuntimeError> {
        Ok(self)
    }

    fn worktree_activity(
        &self,
        checkout: &Path,
        worktree: &Path,
        hint_session: Option<&SessionRef>,
    ) -> Result<WorktreeActivity, RuntimeError> {
        crate::_t3_activity::observe(self, checkout, worktree, hint_session)
    }

    fn shutdown(&self) {
        if let Some(lease) = &self.read_lease {
            lease.shutdown();
        }
    }
}

pub(crate) fn verify_request(request: &RuntimeStart, thread: &Thread) -> Result<(), RuntimeError> {
    if thread.presence() != Presence::Present {
        return Err(failure("start recovery", "thread is not present for work"));
    }
    verify_placement(request, thread)
}

fn placement_preparing(request: &RuntimeStart, thread: &Thread) -> bool {
    let new_worktree = request
        .native_launch
        .as_ref()
        .is_none_or(|launch| launch.existing_worktree.is_none());
    new_worktree
        && request
            .worktree
            .as_ref()
            .is_some_and(|worktree| thread.branch.as_deref() == Some(&worktree.branch))
        && thread.presence() == Presence::Present
        && ThreadStatus::parse(&thread.native_status) == Some(ThreadStatus::Preparing)
        && thread.worktree.is_none()
}

/// What the runtime there says of the thread's branch and worktree: the
/// repository itself is on that computer.
fn verify_placement_elsewhere(request: &RuntimeStart, thread: &Thread) -> Result<(), RuntimeError> {
    if placement_preparing(request, thread) {
        return Err(RuntimeError::PlacementPreparing(thread.session.clone()));
    }
    let existing = request
        .native_launch
        .as_ref()
        .and_then(|launch| launch.existing_worktree.as_ref());
    if existing.is_some_and(|path| thread.worktree.as_ref() != Some(path)) {
        return Err(failure(
            "placement",
            "native successor differs from the captured existing worktree",
        ));
    }
    if request.worktree.as_ref().is_some_and(|worktree| {
        thread.branch.as_deref() != Some(&worktree.branch)
            || thread
                .worktree
                .as_ref()
                .is_none_or(|path| !path.is_absolute())
    }) {
        return Err(failure(
            "start recovery",
            "requested role branch or absolute worktree path is missing",
        ));
    }
    Ok(())
}

fn verify_placement(request: &RuntimeStart, thread: &Thread) -> Result<(), RuntimeError> {
    if request.place.is_some() {
        return verify_placement_elsewhere(request, thread);
    }
    if let Some(path) = request
        .native_launch
        .as_ref()
        .and_then(|launch| launch.existing_worktree.as_ref())
    {
        if !path.is_absolute() || thread.worktree.as_ref() != Some(path) {
            return Err(failure(
                "placement",
                "native successor differs from the captured existing worktree",
            ));
        }
        if request.worktree.is_none() {
            let listing =
                instrukt_core::git::run(&request.checkout, ["worktree", "list", "--porcelain"])
                    .map_err(|e| failure("placement", e.to_string()))?;
            let branch = instrukt_core::git::run(path, ["branch", "--show-current"])
                .map_err(|e| failure("placement", e.to_string()))?;
            if !listing
                .lines()
                .any(|line| line == format!("worktree {}", path.display()))
                || thread.branch.as_deref() != Some(branch.trim())
            {
                return Err(failure(
                    "placement",
                    "native successor lacks its registered phase worktree/branch",
                ));
            }
        }
    }
    if let Some(worktree) = &request.worktree {
        if placement_preparing(request, thread) {
            return Err(RuntimeError::PlacementPreparing(thread.session.clone()));
        }
        if thread.branch.as_deref() != Some(&worktree.branch)
            || thread.worktree.as_ref().is_none_or(|p| !p.is_absolute())
        {
            return Err(failure(
                "start recovery",
                "requested role branch or absolute worktree path is missing",
            ));
        }
        let expected_path = thread
            .worktree
            .as_ref()
            .ok_or_else(|| failure("start recovery", "missing worktree path"))?;
        let registered = instrukt_core::git::registered_worktree(
            &request.checkout,
            expected_path,
            &worktree.branch,
        )
        .map_err(|e| failure("start recovery", e.to_string()))?;
        if !registered {
            return Err(failure(
                "start recovery",
                "returned path is not the requested branch's registered worktree",
            ));
        }
        let head = instrukt_core::git::run(&request.checkout, ["rev-parse", &worktree.branch])
            .map_err(|e| failure("start recovery", e.to_string()))?;
        instrukt_core::git::run(
            &request.checkout,
            ["merge-base", "--is-ancestor", &worktree.base, head.trim()],
        )
        .map_err(|e| {
            failure(
                "start recovery",
                format!("role branch is not rooted at captured base: {e}"),
            )
        })?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeThread {
    thread_id: String,
    project_id: Option<String>,
    title: String,
    status: String,
    branch: Option<String>,
    worktree_path: Option<std::path::PathBuf>,
    pending_request_count: Option<u64>,
    archived: Option<bool>,
    provider_instance_id: Option<String>,
    model: Option<String>,
    #[serde(default)]
    settled: bool,
    settled_at: Option<String>,
    latest_run_id: Option<String>,
    active_run_id: Option<String>,
    updated_at: Option<String>,
    #[serde(flatten)]
    details: serde_json::Map<String, serde_json::Value>,
}

impl NativeThread {
    fn decode(self) -> Result<Thread, RuntimeError> {
        if self.thread_id.is_empty() {
            return Err(failure("decode", "incomplete thread identity"));
        }
        let native_status = ThreadStatus::parse(&self.status).ok_or_else(|| {
            RuntimeError::Observation(format!("unrecognized T3 thread status `{}`", self.status))
        })?;
        let presence = if self.archived == Some(true) {
            Presence::Archived
        } else {
            Presence::Present
        };
        let state = if presence == Presence::Archived {
            SessionState::Gone
        } else if self.pending_request_count.unwrap_or(0) > 0 {
            SessionState::NeedsInput
        } else {
            native_status.state()
        };
        let activity = [self.updated_at.as_deref(), self.settled_at.as_deref()]
            .into_iter()
            .flatten()
            .map(|text| {
                text.parse::<jiff::Timestamp>()
                    .map_err(|e| failure("activity observation", e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .max()
            .map(|at| NativeActivity {
                at,
                source: "t3 updatedAt/settledAt".into(),
                meaning: "native latest activity or settling".into(),
            });
        Ok(Thread {
            session: SessionRef::parse(&format!("t3:{}", self.thread_id))
                .map_err(|e| failure("decode", e.to_string()))?,
            project_id: self.project_id,
            title: Some(self.title),
            lifecycle: instrukt_runtime::ThreadLifecycle::from_observation(state, presence, None)?,
            branch: self.branch,
            worktree: self.worktree_path.filter(|p| !p.as_os_str().is_empty()),
            provider: self.provider_instance_id,
            model: self.model,
            interrupted: native_status == ThreadStatus::Interrupted,
            settled: self.settled,
            settled_at: self.settled_at,
            native_status: self.status,
            run_id: self.active_run_id.or(self.latest_run_id),
            recent_turns: Vec::new(),
            activity,
        })
    }
}

#[derive(Deserialize)]
struct Shown {
    thread: NativeThread,
}

/// What a listing of T3's live projects says of `root`.
fn listed_root(
    projects: &Result<Vec<LiveProject>, ExecutionRootCause>,
    root: &Path,
) -> Result<ExecutionRootStatus, RuntimeError> {
    Ok(ExecutionRootStatus {
        project_id: crate::_t3_readiness::project_id_at(projects, root)?,
        created: false,
    })
}

/// The answer for a `root` T3 was asked to add, from its listing afterwards.
fn added_root(
    projects: &Result<Vec<LiveProject>, ExecutionRootCause>,
    root: &Path,
    created: bool,
) -> Result<ExecutionRootStatus, RuntimeError> {
    let found = listed_root(projects, root)?;
    if found.project_id.is_none() {
        return Err(RuntimeError::ExecutionRootUnavailable {
            checkout: root.to_path_buf(),
            cause: ExecutionRootCause::AdditionRefused,
        });
    }
    Ok(ExecutionRootStatus { created, ..found })
}

fn project_title(root: &Path, home: &Home) -> Option<String> {
    if root.parent() != Some(home.companies_dir().as_path()) {
        return None;
    }
    let name = instrukt_core::ids::ProjectSlug::parse(root.file_name()?.to_str()?).ok()?;
    instrukt_core::config::company_repository(&name)
        .ok()
        .map(|repository| repository.to_string())
}

#[derive(Debug)]
enum ShowError {
    Unavailable(RuntimeError),
    ContractViolation(RuntimeError),
}

impl ShowError {
    fn into_runtime(self) -> RuntimeError {
        match self {
            Self::Unavailable(err) | Self::ContractViolation(err) => err,
        }
    }
}

#[derive(Debug)]
enum PublishableLinkDecision {
    Resolved(Option<String>),
    ContractViolation(RuntimeError),
}

fn parse_show_outcome(
    command: Result<String, RuntimeError>,
    expected_thread_id: &str,
) -> Result<Shown, ShowError> {
    let out = command.map_err(|err| match err {
        RuntimeError::Failed { detail, .. }
            if detail.trim() == format!("Thread {expected_thread_id} is no longer available.") =>
        {
            ShowError::Unavailable(RuntimeError::ThreadNotFound {
                thread_id: expected_thread_id.to_owned(),
            })
        }
        err => ShowError::Unavailable(err),
    })?;
    let shown: Shown = serde_json::from_str(&out).map_err(|e| {
        ShowError::ContractViolation(RuntimeError::InvalidResponse {
            runtime: "t3".into(),
            operation: "show".into(),
            category: match e.classify() {
                serde_json::error::Category::Io => "io",
                serde_json::error::Category::Syntax => "syntax",
                serde_json::error::Category::Data => "data",
                serde_json::error::Category::Eof => "eof",
            },
            line: e.line(),
            column: e.column(),
        })
    })?;
    if shown.thread.thread_id != expected_thread_id {
        return Err(ShowError::ContractViolation(RuntimeError::Observation(
            "t3 show response identifies a different thread".into(),
        )));
    }
    if shown.thread.pending_request_count.is_none() || shown.thread.archived.is_none() {
        return Err(ShowError::ContractViolation(RuntimeError::Observation(
            "t3 show response is missing observation metadata".into(),
        )));
    }
    Ok(shown)
}

fn decide_publishable_link(
    show: Result<Shown, ShowError>,
    expected_thread_id: &str,
) -> PublishableLinkDecision {
    match show {
        Ok(shown) => PublishableLinkDecision::Resolved(extract_publishable_hosted_link(
            &shown.thread.details,
            expected_thread_id,
        )),
        Err(ShowError::Unavailable(_)) => PublishableLinkDecision::Resolved(None),
        Err(ShowError::ContractViolation(err)) => PublishableLinkDecision::ContractViolation(err),
    }
}

// Matches T3's `hostedSegment`: only ASCII alphanumerics, `-`, and `_` stay unescaped.
const HOSTED_SEGMENT: &percent_encoding::AsciiSet =
    &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'_');

fn extract_publishable_hosted_link(
    details: &serde_json::Map<String, serde_json::Value>,
    expected_thread_id: &str,
) -> Option<String> {
    let raw = details
        .get("link")?
        .as_str()
        .filter(|_| !expected_thread_id.is_empty())?;
    let parsed = url::Url::parse(raw).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str() != Some("app.t3.codes")
        || parsed.port().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let mut segments = parsed.path_segments()?;
    let (route, env_segment, _) = (segments.next()?, segments.next()?, segments.next()?);
    if route != "threads" || segments.next().is_some() {
        return None;
    }
    let env_id = uuid::Uuid::parse_str(env_segment).ok()?;
    let encoded_thread = percent_encoding::utf8_percent_encode(expected_thread_id, HOSTED_SEGMENT);
    let canonical = format!(
        "https://app.t3.codes/threads/{}/{encoded_thread}",
        env_id.hyphenated()
    );
    (raw == canonical && parsed.as_str() == canonical).then_some(canonical)
}

fn extract_http_link(details: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    let raw = details.get("link")?.as_str()?.trim();
    let parsed = url::Url::parse(raw).ok()?;
    if matches!(parsed.scheme(), "http" | "https") && parsed.has_host() {
        Some(parsed.into())
    } else {
        None
    }
}

fn failure(operation: &str, detail: impl Into<String>) -> RuntimeError {
    RuntimeError::Failed {
        runtime: "t3".into(),
        operation: operation.into(),
        detail: detail.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_runtime::{NativeLaunch, WorktreeRequest};

    fn new_worktree_request() -> RuntimeStart {
        RuntimeStart {
            place: None,
            launch_modes: None,
            native_launch: Some(NativeLaunch {
                command_id: "instrukt:launch:1".into(),
                thread_id: "instrukt:launch:1".into(),
                project_id: "project".into(),
                existing_worktree: None,
            }),
            selection: None,
            selection_evidence: None,
            checkout: std::path::PathBuf::from("/checkout"),
            key: "instrukt:todo:demo/parser:todo-owner:1".into(),
            title: "parser".into(),
            brief: "Assignment.".into(),
            worktree: Some(WorktreeRequest {
                from: "origin/main".into(),
                base: "base".into(),
                branch: "parser/work".into(),
            }),
            candidates: None,
        }
    }

    fn shown_without_worktree(status: &str) -> Thread {
        let native: NativeThread = serde_json::from_value(serde_json::json!({
            "threadId": "instrukt:launch:1", "projectId": "project", "title": "parser",
            "status": status, "branch": "parser/work", "worktreePath": null,
            "pendingRequestCount": 0, "archived": false,
            "latestRunId": "run:1", "activeRunId": if status == "failed" { None } else { Some("run:1") },
        }))
        .unwrap();
        native.decode().unwrap()
    }

    #[test]
    fn a_new_worktree_t3_is_still_preparing_is_pending_placement() {
        let thread = shown_without_worktree("preparing");
        let outcome = verify_request(&new_worktree_request(), &thread);
        assert!(
            matches!(outcome, Err(RuntimeError::PlacementPreparing(ref session)) if *session == thread.session)
        );
    }

    #[test]
    fn a_company_home_is_titled_with_its_repository_name() {
        let home = Home::at_user_home("/machine".into());
        let company = instrukt_core::ids::ProjectSlug::parse("acme").unwrap();
        assert_eq!(
            project_title(&home.company_dir(&company), &home),
            Some(
                instrukt_core::config::company_repository(&company)
                    .unwrap()
                    .to_string()
            )
        );
    }

    #[test]
    fn a_checkout_inside_a_company_home_keeps_the_runtime_title() {
        let home = Home::at_user_home("/machine".into());
        let company = instrukt_core::ids::ProjectSlug::parse("acme").unwrap();
        let checkout = home.company_dir(&company).join("projects").join("site");
        assert_eq!(project_title(&checkout, &home), None);
    }

    #[test]
    fn a_failed_preparation_on_the_requested_branch_is_a_failed_placement() {
        let outcome = verify_request(&new_worktree_request(), &shown_without_worktree("failed"));
        assert!(matches!(outcome, Err(RuntimeError::Failed { .. })));
    }

    fn link_details(val: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        let mut map = serde_json::Map::new();
        map.insert("link".into(), val);
        map
    }

    #[test]
    fn extract_http_link_returns_valid_https_url() {
        assert_eq!(
            extract_http_link(&link_details(serde_json::json!(
                "https://example.test/threads/s1"
            ))),
            Some("https://example.test/threads/s1".into())
        );
    }

    #[test]
    fn extract_http_link_returns_valid_http_url() {
        assert_eq!(
            extract_http_link(&link_details(serde_json::json!(
                "http://127.0.0.1:3773/threads/s1"
            ))),
            Some("http://127.0.0.1:3773/threads/s1".into())
        );
    }

    #[test]
    fn extract_http_link_returns_none_when_link_field_is_absent() {
        assert_eq!(extract_http_link(&serde_json::Map::new()), None);
    }

    #[test]
    fn extract_http_link_rejects_unparseable_url() {
        assert_eq!(
            extract_http_link(&link_details(serde_json::json!("https://"))),
            None
        );
    }

    #[test]
    fn extract_http_link_rejects_non_http_scheme() {
        assert_eq!(
            extract_http_link(&link_details(serde_json::json!("javascript:alert(1)"))),
            None
        );
    }

    #[test]
    fn extract_publishable_hosted_link_preserves_delegated_percent_encoding() {
        let id = "thread:delegated-task:command%3Amcp%3A00000000-0000-4000-8000-000000000001%3Adelegate-task%3A00000000-0000-4000-8000-000000000002";
        let raw = "https://app.t3.codes/threads/11111111-2222-4333-8444-555555555555/thread%3Adelegated-task%3Acommand%253Amcp%253A00000000-0000-4000-8000-000000000001%253Adelegate-task%253A00000000-0000-4000-8000-000000000002";
        let link = extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), id)
            .expect("canonical delegated link must be admitted");
        insta::assert_snapshot!(
            link,
            @"https://app.t3.codes/threads/11111111-2222-4333-8444-555555555555/thread%3Adelegated-task%3Acommand%253Amcp%253A00000000-0000-4000-8000-000000000001%253Adelegate-task%253A00000000-0000-4000-8000-000000000002"
        );
    }

    #[test]
    fn extract_publishable_hosted_link_rejects_link_to_different_thread() {
        let raw = "https://app.t3.codes/threads/11111111-2222-4333-8444-555555555555/other-thread";
        assert_eq!(
            extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), "expected-id"),
            None
        );
    }

    #[test]
    fn extract_publishable_hosted_link_rejects_non_https_scheme() {
        let raw = "http://app.t3.codes/threads/11111111-2222-4333-8444-555555555555/s1";
        assert_eq!(
            extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), "s1"),
            None
        );
    }

    #[test]
    fn extract_publishable_hosted_link_rejects_private_authority() {
        let raw = "https://my-host.local/threads/11111111-2222-4333-8444-555555555555/s1";
        assert_eq!(
            extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), "s1"),
            None
        );
    }

    #[test]
    fn extract_publishable_hosted_link_rejects_credentials() {
        let raw = "https://user:pass@app.t3.codes/threads/11111111-2222-4333-8444-555555555555/s1";
        assert_eq!(
            extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), "s1"),
            None
        );
    }

    #[test]
    fn extract_publishable_hosted_link_rejects_query() {
        let raw = "https://app.t3.codes/threads/11111111-2222-4333-8444-555555555555/s1?x=1";
        assert_eq!(
            extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), "s1"),
            None
        );
    }

    #[test]
    fn extract_publishable_hosted_link_rejects_fragment() {
        let raw = "https://app.t3.codes/threads/11111111-2222-4333-8444-555555555555/s1#frag";
        assert_eq!(
            extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), "s1"),
            None
        );
    }

    #[test]
    fn extract_publishable_hosted_link_rejects_extra_path_segment() {
        let raw = "https://app.t3.codes/threads/11111111-2222-4333-8444-555555555555/s1/extra";
        assert_eq!(
            extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), "s1"),
            None
        );
    }

    #[test]
    fn extract_publishable_hosted_link_rejects_non_canonical_environment_uuid() {
        let raw = "https://app.t3.codes/threads/11111111222243338444555555555555/s1";
        assert_eq!(
            extract_publishable_hosted_link(&link_details(serde_json::json!(raw)), "s1"),
            None
        );
    }

    #[test]
    fn publishable_link_decision_returns_none_on_nonzero_show_exit() {
        let decision = decide_publishable_link(
            parse_show_outcome(Err(failure("show", "native command exited nonzero")), "s1"),
            "s1",
        );
        assert!(matches!(decision, PublishableLinkDecision::Resolved(None)));
    }

    #[test]
    fn publishable_link_decision_flags_malformed_show_json_as_contract_violation() {
        let decision =
            decide_publishable_link(parse_show_outcome(Ok("{not json".into()), "s1"), "s1");
        assert!(matches!(
            decision,
            PublishableLinkDecision::ContractViolation(RuntimeError::InvalidResponse { .. })
        ));
    }

    #[test]
    fn publishable_link_decision_flags_wrong_thread_show_response_as_contract_violation() {
        let raw = r#"{"thread":{"threadId":"other","title":"t","status":"idle","pendingRequestCount":0,"archived":false},"messages":[]}"#;
        let decision = decide_publishable_link(parse_show_outcome(Ok(raw.into()), "s1"), "s1");
        assert!(matches!(
            decision,
            PublishableLinkDecision::ContractViolation(RuntimeError::Observation(_))
        ));
    }

    #[test]
    fn publishable_link_decision_flags_missing_show_metadata_as_contract_violation() {
        let raw = r#"{"thread":{"threadId":"s1","title":"t","status":"idle"},"messages":[]}"#;
        let decision = decide_publishable_link(parse_show_outcome(Ok(raw.into()), "s1"), "s1");
        assert!(matches!(
            decision,
            PublishableLinkDecision::ContractViolation(RuntimeError::Observation(_))
        ));
    }

    #[test]
    fn send_certainly_rejected_recognizes_permanent_refused_error() {
        let adapter = T3::with_env(instrukt_core::config::Env::default());
        let session = SessionRef::parse("t3:thread-1").unwrap();
        assert!(adapter.send_certainly_rejected(
            &session,
            &RuntimeError::Refused("turn files exceed limit".into())
        ));
    }
}
