//! A developer's computer with one project, its work record and the runner's
//! wake-up over them, all in this process: the store, the workflow, the
//! published procedures and git are real. Only the runtime is a stand-in, and
//! the time of a wake-up is a value.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use instrukt_core::config::{
    AgentSelection, Env, GLOBAL_SCHEMA_VERSION, NativeCapabilities, PROJECT_SCHEMA_VERSION,
    RuntimeDeclaration, install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup, CoreWiring};
use instrukt_core::publication::{SyncRequest, sync};
use instrukt_core::state_db::StateDb;
use instrukt_runner::interfaces::{
    Claimant, Claims as _, ProjectRef, RunnerWiring, TaskSchedule, TodoKind, WorkPorts,
};
use instrukt_runner::runner::{RunnerContext, TickOutcome, tick};
use instrukt_runtime::{
    Capability, DeliveryRealization, DispatchError, ExecutionRootMode, ExecutionRootStatus,
    HostPressure, HostRoom, InputObservation, InputState, ObservedSnapshot, Presence,
    ProviderSnapshot, Readiness, RuntimeAdapter, RuntimeError, RuntimeFactory, RuntimeRegistry,
    RuntimeStart, SelectionOperation, SendEvidence, SessionState, Thread, ThreadLifecycle,
    TurnFile,
};
use instrukt_test_support::github::{FakeGitHub, sync_auth_clock};
use instrukt_test_support::repo;
use instrukt_todos::evidence::{ApprovalGate, StampFact, TaskResult, artifact_names};
use instrukt_todos::work::{
    AttemptRequest, CreateRequest, ManualHold, NativeBinding, StampRequest, TodoAddress,
    TodoRecord, UpdateRequest, Work, WorkError,
};
use instrukt_todos::workflow::Workflow;
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// What a prepared task is to do.
const PLAN: &str = "Collect the week's merged work and post a summary.";

const WORKFLOW: &str =
    "orchestrator: todo-owner\nrequires: []\nroles: [todo-owner, task-preparer]\n";

/// One conversation of the stand-in runtime.
#[derive(Clone)]
struct Conversation {
    state: SessionState,
    received: Vec<String>,
    /// How it was started, and how many conversations there were before.
    start: Option<(usize, RuntimeStart)>,
    worktree: Option<PathBuf>,
}

/// How a start goes wrong.
#[derive(Clone, Copy)]
pub enum BadStart {
    /// The runtime refuses it: nothing was started.
    Refused,
    /// The runtime does not say what became of it.
    Unanswered,
}

/// What became of each command, by its identity.
#[derive(Default)]
struct Commands {
    accepted: BTreeSet<String>,
    rejected: BTreeSet<String>,
}

/// The runtime at the runner's boundary: it keeps conversations and what each
/// was sent, and answers as told.
#[derive(Default)]
pub struct Runtime {
    conversations: Mutex<BTreeMap<String, Conversation>>,
    /// Commands are rejected now, and their identities from then on.
    rejecting: Mutex<bool>,
    commands: Mutex<Commands>,
    /// How the next start goes wrong, if it does.
    next_start: Mutex<Option<BadStart>>,
    /// What the next reading of readiness answers; a refusal without one.
    snapshot: Mutex<Option<ProviderSnapshot>>,
    published: Mutex<Option<Arc<ObservedSnapshot>>>,
}

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap()
}

impl Runtime {
    fn with<T>(
        &self,
        session: &SessionRef,
        act: impl FnOnce(&mut Conversation) -> T,
    ) -> Result<T, RuntimeError> {
        locked(&self.conversations)
            .get_mut(session.id.as_str())
            .map(act)
            .ok_or_else(|| RuntimeError::ThreadNotFound {
                thread_id: session.id.to_string(),
            })
    }

    /// A conversation a developer opened, resting.
    pub fn open(&self, id: &str) -> SessionRef {
        locked(&self.conversations).insert(
            id.to_owned(),
            Conversation {
                state: SessionState::InputReady,
                received: Vec::new(),
                start: None,
                worktree: None,
            },
        );
        SessionRef::parse(&format!("t3:{id}")).unwrap()
    }

    pub fn set(&self, session: &SessionRef, state: SessionState) {
        self.with(session, |conversation| conversation.state = state)
            .unwrap();
    }

    /// What `session` was sent after it was opened.
    pub fn received(&self, session: &SessionRef) -> Vec<String> {
        self.with(session, |conversation| conversation.received.clone())
            .unwrap()
    }

    /// The conversations the runner started, in order.
    pub fn started(&self) -> Vec<(SessionRef, RuntimeStart)> {
        let conversations = locked(&self.conversations);
        let mut started: Vec<_> = conversations
            .iter()
            .filter_map(|(id, conversation)| conversation.start.as_ref().map(|start| (id, start)))
            .collect();
        started.sort_by_key(|(_, (before, _))| *before);
        started
            .into_iter()
            .map(|(id, (_, start))| {
                let session = SessionRef::parse(&format!("t3:{id}")).unwrap();
                (session, start.clone())
            })
            .collect()
    }

    /// Where `session` works, once it has a workspace of its own.
    pub fn worktree(&self, session: &SessionRef) -> PathBuf {
        self.with(session, |conversation| conversation.worktree.clone())
            .unwrap()
            .unwrap()
    }

    pub fn reject_commands(&self, rejecting: bool) {
        *locked(&self.rejecting) = rejecting;
    }

    pub fn fail_next_start(&self, how: BadStart) {
        *locked(&self.next_start) = Some(how);
    }

    /// What the runtime reports of its providers at the next reading; later
    /// ones fail.
    pub fn report(&self, snapshot: ProviderSnapshot) {
        *locked(&self.snapshot) = Some(snapshot);
    }
}

struct Adapter(Arc<Runtime>);

impl CallerIdentityLookup for Adapter {
    fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
        None
    }
    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }
}

struct Reading(Arc<Runtime>);

impl Readiness for Reading {
    fn refresh(
        &mut self,
        _: &Home,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Arc<ObservedSnapshot>, RuntimeError> {
        let snapshot = locked(&self.0.snapshot)
            .take()
            .ok_or_else(|| RuntimeError::Refused("no readiness".into()))?;
        let observed = Arc::new(ObservedSnapshot {
            at: clock(),
            snapshot,
        });
        *locked(&self.0.published) = Some(Arc::clone(&observed));
        Ok(observed)
    }
    fn stopper(&self) -> Box<dyn Fn() + Send + Sync> {
        Box::new(|| {})
    }
}

impl RuntimeAdapter for Adapter {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn readiness(&self) -> Option<Box<dyn Readiness>> {
        Some(Box::new(Reading(Arc::clone(&self.0))))
    }
    fn last_snapshot(&self) -> Option<Arc<ObservedSnapshot>> {
        locked(&self.0.published).clone()
    }
    fn provider_snapshot(&self, _: &Home) -> Result<ProviderSnapshot, RuntimeError> {
        Err(RuntimeError::Refused("unused".into()))
    }
    fn room(&self, _: &Home) -> Result<HostRoom, RuntimeError> {
        Ok(HostRoom {
            strains: Vec::new(),
            pressure: HostPressure::default(),
            idle_cores: 4.0,
        })
    }
    fn selection_realization(&self, _: SelectionOperation) -> String {
        String::new()
    }
    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
        selection.clone()
    }
    fn launch_scope(&self, _: &Home) -> String {
        String::new()
    }
    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        _: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError> {
        let mut resolved = request.clone();
        if let Some(launch) = resolved.native_launch.as_mut() {
            launch.project_id = "demo".into();
        }
        Ok(resolved)
    }
    fn accepted_start(&self, _: &RuntimeStart) -> Result<bool, RuntimeError> {
        Ok(false)
    }
    fn create_thread(
        &self,
        request: &RuntimeStart,
        _: &[TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        match locked(&self.0.next_start).take() {
            Some(BadStart::Refused) => return Err(RuntimeError::Refused("stand-in".into())),
            Some(BadStart::Unanswered) => {
                return Err(RuntimeError::Observation("stand-in".into()));
            }
            None => {}
        }
        let mut conversations = locked(&self.0.conversations);
        // The runner names the conversation before it asks for it.
        let named = request.native_launch.as_ref();
        let id = named
            .map(|launch| launch.thread_id.clone())
            .ok_or_else(|| RuntimeError::Refused("the start names no conversation".into()))?;
        let worktree = request.worktree.as_ref().map(|asked| {
            let path = request
                .checkout
                .with_file_name(asked.branch.replace('/', "-"));
            let target = path.display().to_string();
            let add = ["worktree", "add", "-q", "-b", &asked.branch, &target];
            repo::git(&request.checkout, add.iter().copied().chain([&*asked.base]))
                .map(|_| path)
                .map_err(|error| RuntimeError::Observation(error.to_string()))
        });
        let worktree = worktree.transpose()?;
        let before = conversations.len();
        conversations.insert(
            id.clone(),
            Conversation {
                state: SessionState::Running,
                received: Vec::new(),
                start: Some((before, request.clone())),
                worktree,
            },
        );
        SessionRef::parse(&format!("t3:{id}"))
            .map_err(|error| RuntimeError::Observation(error.to_string()))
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
        Ok(ExecutionRootStatus {
            project_id: Some("demo".into()),
            created: false,
        })
    }
    fn delivery_realization(&self) -> DeliveryRealization {
        DeliveryRealization::Queued
    }
    fn supports(&self, _: Capability) -> bool {
        true
    }
    fn observe_send(
        &self,
        _: &SessionRef,
        _: &str,
        command_id: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError> {
        let accepted = &locked(&self.0.commands).accepted;
        Ok(if command_id.is_some_and(|id| accepted.contains(id)) {
            SendEvidence::Accepted
        } else {
            SendEvidence::IdleWithoutInput
        })
    }
    fn observe_input(
        &self,
        session: &SessionRef,
        _: &str,
        now: Timestamp,
    ) -> Result<InputObservation, RuntimeError> {
        self.0.with(session, |_| InputObservation {
            state: InputState::Consumed,
            reference: Some("run-1".into()),
            source: "stand-in".into(),
            observed_at: now,
        })
    }
    fn list(&self, _: &Path) -> Result<Vec<Thread>, RuntimeError> {
        Ok(Vec::new())
    }
    fn dispatch_send(
        &self,
        session: &SessionRef,
        command_id: &str,
        text: &str,
        _: &[TurnFile],
        before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        before_write().map_err(DispatchError::BeforeWrite)?;
        let mut commands = locked(&self.0.commands);
        if *locked(&self.0.rejecting) {
            commands.rejected.insert(command_id.to_owned());
        }
        if commands.rejected.contains(command_id) {
            return Err(DispatchError::AfterFrame(
                RuntimeError::CommandPreviouslyRejected {
                    command_id: command_id.to_owned(),
                    detail: "stand-in".into(),
                },
            ));
        }
        self.send(session, text)
            .map_err(DispatchError::AfterFrame)?;
        commands.accepted.insert(command_id.to_owned());
        Ok(())
    }
    fn send(&self, session: &SessionRef, text: &str) -> Result<(), RuntimeError> {
        self.0.with(session, |conversation| {
            conversation.received.push(text.to_owned());
            conversation.state = SessionState::Running;
        })
    }
    fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
        let known = self.0.with(session, |conversation| conversation.clone());
        let presence = if known.is_ok() {
            Presence::Present
        } else {
            Presence::Absent
        };
        let conversation = known.unwrap_or(Conversation {
            state: SessionState::Gone,
            received: Vec::new(),
            start: None,
            worktree: None,
        });
        let start = conversation.start.as_ref().map(|(_, start)| start);
        let selection = start.and_then(|start| start.selection.as_ref());
        Ok(Thread {
            session: session.clone(),
            project_id: start
                .and_then(|start| start.native_launch.as_ref())
                .map(|launch| launch.project_id.clone()),
            title: start.map(|start| start.title.clone()),
            lifecycle: ThreadLifecycle::from_observation(conversation.state, presence, None)?,
            branch: start
                .and_then(|start| start.worktree.as_ref())
                .map(|worktree| worktree.branch.clone()),
            worktree: conversation.worktree,
            provider: selection.map(|selection| selection.instance.to_string()),
            model: selection.map(|selection| selection.model.clone()),
            interrupted: false,
            settled: false,
            settled_at: None,
            native_status: String::new(),
            run_id: None,
            activity: None,
            recent_turns: Vec::new(),
        })
    }
}

struct Factory(Arc<Runtime>);

impl RuntimeFactory for Factory {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn create(&self, _: &Env) -> Arc<dyn RuntimeAdapter> {
        Arc::new(Adapter(Arc::clone(&self.0)))
    }
}

/// An agent session that runs a command.
struct Caller(SessionRef);

impl CallerIdentityLookup for Caller {
    fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
        Some(CallerIdentity {
            session: self.0.clone(),
            agent: None,
        })
    }
    fn caller_variables(&self) -> &'static [&'static str] {
        &["T3CODE_THREAD_ID"]
    }
}

pub struct Computer {
    dir: tempfile::TempDir,
    pub home: Home,
    pub project: ProjectRef,
    pub runtime: Arc<Runtime>,
    clock: Arc<Mutex<Timestamp>>,
}

pub fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

pub fn slug(text: &str) -> TodoSlug {
    TodoSlug::parse(text).unwrap()
}

fn procedure(title: &str, role: &str) -> String {
    format!(
        "---\ndescription: The {role}'s procedure.\nrole: {role}\nparameters:\n  - name: slug\n    required: true\n---\n\n\
         # {title} — Procedure\n\n## Goal\n\nDo the work.\n\n## Preconditions\n\nText.\n\n## Steps\n\nText.\n\n\
         ## Outputs\n\nText.\n\n## Recovery\n\nText.\n"
    )
}

impl Computer {
    /// A published project whose todos are picked up as `autostart` says.
    pub fn new(autostart: &str) -> Self {
        static RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
            name: "t3",
            purges_threads: false,
            worktree_create: true,
            worktree_attach: true,
            cold_text_source: true,
            link: false,
            notify: false,
            unattended_agent_selection: true,
            native_capabilities: NativeCapabilities {
                shared_delegation: true,
                worktree_attach: true,
                agent_selection: true,
            },
            turn_files: None,
            shipped_yaml: "",
            legacy_history_normalizer: None,
        };
        static DECLARATIONS: [&RuntimeDeclaration; 1] = [&RUNTIME];
        install_runtime_declarations(&DECLARATIONS);

        let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().join("home"));
        fsx::create_dir_all(home.root()).unwrap();
        fsx::write(
            home.global_config(),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nmodules: {{history: false}}\nrunner:\n  runtime: t3\n  \
                 disk_headroom_floor: 1\n  notify: >-\n    sh -c 'printf \"%s\\n\" \"$1\" >> \"$0\"' '{}'\n\
                 llm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
                dir.path().join("notified").display()
            ),
        )
        .unwrap();

        let root = dir.path().join("demo");
        fsx::create_dir_all(&root).unwrap();
        // The physical path, as git names it.
        let root = root.canonicalize().unwrap();
        repo::git(&root, ["init", "-q", "-b", "main"]).unwrap();
        // Production `Work` resolves the human actor from the repository's
        // local Git identity when no agent session is active.
        repo::git(&root, ["config", "user.name", "Developer"]).unwrap();
        repo::git(&root, ["config", "user.email", "dev@example.test"]).unwrap();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fsx::create_dir_all(path.parent().unwrap()).unwrap();
            fsx::write(path, text).unwrap();
        };
        write("instrukt.yaml", &layer(autostart));
        write("docs/domain/acme/workflow/workflow.yaml", WORKFLOW);
        write(
            "docs/domain/acme/procedure/overview.md",
            &procedure("Overview", "todo-owner"),
        );
        write(
            "docs/domain/acme/procedure/prepare-task.md",
            &procedure("Prepare a task", "task-preparer"),
        );
        let origin = dir.path().join("origin.git");
        fsx::create_dir_all(&origin).unwrap();
        repo::git(&origin, ["init", "--bare", "-q", "-b", "main"]).unwrap();
        repo::git(&root, ["remote", "add", "origin", origin.to_str().unwrap()]).unwrap();
        let computer = Self {
            dir,
            home,
            project: ProjectRef {
                slug: ProjectSlug::parse("demo").unwrap(),
                root,
            },
            runtime: Arc::default(),
            clock: Arc::new(Mutex::new(at("2030-01-06T08:00:00Z"))),
        };
        computer.commit("docs: the acme flavor");
        // As every clone has it; without it instrukt asks git in several ways
        // for the default branch, each time.
        let head = ["remote", "set-head", "origin", "main"];
        repo::git(&computer.project.root, head).unwrap();
        sync(&SyncRequest {
            home: &computer.home,
            cwd: &computer.project.root,
            wiring: &CoreWiring::default(),
            now: computer.now(),
        })
        .unwrap();
        computer.commit("docs: what publishing wrote");
        computer
    }

    fn commit(&self, subject: &str) {
        let root = &self.project.root;
        repo::git(root, ["add", "--all"]).unwrap();
        repo::git(root, ["commit", "-q", "--allow-empty", "-m", subject]).unwrap();
        repo::git(root, ["push", "-qu", "origin", "main"]).unwrap();
    }

    /// Commits other pickup settings.
    pub fn set_autostart(&self, autostart: &str) {
        fsx::write(self.project.root.join("instrukt.yaml"), layer(autostart)).unwrap();
        self.commit("chore: change pickup");
    }

    /// Has both roles run on the first of `choices`, each a profile and its
    /// model, that can.
    pub fn set_models(&self, choices: &[(&str, &str)]) {
        let candidates: String = choices
            .iter()
            .map(|(profile, model)| format!("      - {{profile: {profile}, model: {model}}}\n"))
            .collect();
        let roles: String = ["todo-owner", "task-preparer"]
            .iter()
            .map(|role| {
                format!(
                    "  {role}:\n    class: agent\n    can: [read, worker, record, orchestrate]\n    candidates:\n{candidates}"
                )
            })
            .collect();
        fsx::write(
            self.home.agents_file(),
            format!("schema_version: 5\nroles:\n{roles}"),
        )
        .unwrap();
    }

    fn now(&self) -> Timestamp {
        *locked(&self.clock)
    }

    fn work_in(&self, env: Env) -> Work {
        let clock = Arc::clone(&self.clock);
        Work::new(
            self.home.clone(),
            env,
            Arc::new(move || *locked(&clock)),
            self.runtimes(),
        )
    }

    fn runtimes(&self) -> RuntimeRegistry {
        RuntimeRegistry::new().with(Arc::new(Factory(Arc::clone(&self.runtime))))
    }

    /// The work record as the developer uses it.
    pub fn work(&self) -> Work {
        self.work_in(Env::default())
    }

    /// The work record as the agent in `session` uses it.
    pub fn work_as(&self, session: &SessionRef) -> Work {
        self.work_in(Env::default().with_caller(&Caller(session.clone())))
    }

    /// The runner's wake-up at `moment`, as the scheduler gives it.
    pub fn wake(&self, moment: &str) {
        *locked(&self.clock) = at(moment);
        sync_auth_clock(self.home.user_home(), Some(moment)).unwrap();
        let work = Arc::new(self.work());
        let workflow = Arc::new(Workflow::new(
            self.home.clone(),
            work.clone(),
            Env::default(),
        ));
        let wiring = RunnerWiring {
            runtimes: self.runtimes(),
            work: Some(WorkPorts {
                pickup: work.clone(),
                claims: work.clone(),
                bindings: work.clone(),
                reflection: work.clone(),
                firings: work.clone(),
                holds: work.clone(),
                retention: work.clone(),
                reclamation: work.clone(),
                fleet: work.clone(),
                placements: work.clone(),
                open_sessions: work,
            }),
            workflow: Some(workflow.clone()),
            standings: Some(workflow),
            ..RunnerWiring::default()
        };
        let meter = instrukt_outside::CallMeter::new();
        let env = Env::default();
        let context = RunnerContext {
            home: &self.home,
            env: &env,
            tz: &TimeZone::UTC,
            wiring: &wiring,
            reports: &Default::default(),
            meter: &meter,
        };
        let outcome = tick(&context, &|| at(moment)).unwrap();
        assert_eq!(outcome, TickOutcome::Done);
    }

    /// Creates the todo `name`, approved for work.
    pub fn create(&self, name: &str, kind: TodoKind, schedule: Option<&str>, after: &[&str]) {
        self.work()
            .create(
                &self.project,
                CreateRequest {
                    slug: slug(name),
                    content: "Post the weekly status summary.".into(),
                    kind,
                    icebox: false,
                    after: after.iter().map(|name| slug(name)).collect(),
                    group: None,
                    schedule: schedule.map(|text| TaskSchedule::parse(text).unwrap()),
                    catch_up: None,
                    human_involved: Some(false),
                    hold: None,
                },
            )
            .unwrap();
    }

    /// Creates the task `name` and has a conversation of its own write its
    /// plan, which nobody approved yet.
    pub fn prepared_task(&self, name: &str, schedule: Option<&str>, after: &[&str]) -> SessionRef {
        self.create(name, TodoKind::Task, schedule, after);
        let preparer = self.runtime.open(&format!("preparer-of-{name}"));
        self.write_plan(&preparer, name, PLAN);
        preparer
    }

    /// A prepared task whose plan the developer approved.
    pub fn approved_task(&self, name: &str, schedule: Option<&str>, after: &[&str]) -> SessionRef {
        let preparer = self.prepared_task(name, schedule, after);
        self.approve(name);
        preparer
    }

    /// An approved task whose plan a conversation wrote that `lead` handed the
    /// preparation to: `(lead, preparer)`.
    pub fn delegated_task(&self, name: &str) -> (SessionRef, SessionRef) {
        self.create(name, TodoKind::Task, None, &[]);
        let lead = self.runtime.open("lead");
        let child = self.runtime.open("child");
        let role = RoleName::parse("task-preparer").unwrap();
        let todo = slug(name);
        let leading = self.work_as(&lead);
        leading
            .record_claim(&self.project, &todo, &Claimant::Session(lead.clone()))
            .unwrap();
        let reserved = leading
            .prepare_attempt(
                &self.project,
                &AttemptRequest {
                    todo: &todo,
                    role: &role,
                    procedure: Some("acme/procedure/prepare-task"),
                    args: Some(name),
                    brief: "Draft the plan.",
                },
            )
            .unwrap();
        leading
            .bind_attempt(
                &self.project,
                &NativeBinding {
                    todo: &todo,
                    role: &role,
                    attempt: reserved.assignment.attempt,
                    session: &child,
                    worktree: None,
                    branch: None,
                    base: None,
                },
            )
            .unwrap();
        self.write_plan(&child, name, PLAN);
        self.stamp(&self.work_as(&child), name, &StampRequest::RoleComplete)
            .unwrap();
        self.unclaim(&lead, name);
        self.approve(name);
        (lead, child)
    }

    /// `session` hands its claim on `name` back.
    pub fn unclaim(&self, session: &SessionRef, name: &str) {
        let unclaim = UpdateRequest {
            unclaim: true,
            ..UpdateRequest::default()
        };
        self.work_as(session)
            .update(&self.project, &slug(name), unclaim, None)
            .unwrap();
    }

    pub fn write_plan(&self, session: &SessionRef, name: &str, plan: &str) {
        self.work_as(session)
            .write_artifact(&self.project, &slug(name), artifact_names::TASK_PLAN, plan)
            .unwrap();
    }

    pub fn approve(&self, name: &str) {
        let approval = StampRequest::Approval {
            gate: ApprovalGate::Task,
            reasoning: None,
        };
        self.stamp(&self.work(), name, &approval).unwrap();
    }

    pub fn stamp(&self, work: &Work, name: &str, stamp: &StampRequest) -> Result<(), WorkError> {
        work.stamp(&self.project, &slug(name), stamp, &self.project.root, None)
            .map(|_| ())
    }

    /// `session` reports how its run of `name` at `occurrence` ended, and
    /// rests.
    pub fn report_outcome(
        &self,
        session: &SessionRef,
        name: &str,
        result: TaskResult,
        occurrence: Option<&str>,
    ) -> Result<(), WorkError> {
        let failed = result == TaskResult::Error;
        let outcome = StampRequest::TaskOutcome {
            result,
            reason: failed.then(|| "the target refused our credentials".into()),
            occurrence: occurrence.map(at),
        };
        self.stamp(&self.work_as(session), name, &outcome)?;
        self.runtime.set(session, SessionState::InputReady);
        Ok(())
    }

    pub fn update(&self, name: &str, update: UpdateRequest) {
        self.work()
            .update(&self.project, &slug(name), update, None)
            .unwrap();
    }

    /// Reflects the project to a GitHub of its own.
    pub fn connect_github(&self) -> FakeGitHub {
        let github = FakeGitHub::start(|error| {
            assert!(std::thread::panicking(), "{error}");
        })
        .unwrap();
        github
            .configure_at(self.home.user_home(), self.home.root())
            .unwrap();
        github.add_repo("acme/demo").unwrap();
        github
    }

    pub fn hold(&self, name: &str) {
        self.update(
            name,
            UpdateRequest {
                hold: Some(ManualHold {
                    reason: "waiting on review".into(),
                    needs_human: true,
                }),
                ..UpdateRequest::default()
            },
        );
    }

    pub fn record(&self, name: &str) -> TodoRecord {
        let address = TodoAddress {
            slug: slug(name),
            identity: None,
        };
        self.work().show(&self.project, &address).unwrap().record
    }

    /// The occurrences of `name` recorded as started, in order.
    pub fn started_runs(&self, name: &str) -> Vec<Timestamp> {
        self.record(name)
            .stamps
            .iter()
            .filter_map(|stamp| match stamp.fact {
                StampFact::TaskFiringStarted { occurrence } => Some(occurrence),
                _ => None,
            })
            .collect()
    }

    /// The state database, for evidence an earlier version left.
    pub fn db(&self) -> StateDb {
        StateDb::open(&self.home).unwrap()
    }

    /// How often the coordinator was told that `name` does not go on.
    pub fn stalled(&self, name: &str) -> i64 {
        self.db()
            .conn()
            .query_row(
                "SELECT count(*) FROM events WHERE name='runner.attention.execution_stalled'
                 AND json_extract(payload, '$.todo')=?1",
                [name],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// What the operator was notified of, in order.
    pub fn notified(&self) -> Vec<String> {
        let path: PathBuf = self.dir.path().join("notified");
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn layer(autostart: &str) -> String {
    format!(
        "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: true}}\n\
         runner: {{autostart: {{{autostart}}}}}\nworkflow: {{domain: acme}}\n\
         github: {{repository: acme/demo}}\n"
    )
}
