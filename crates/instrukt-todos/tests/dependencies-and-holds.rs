//! Focused isolated-store integration tests for structural-holder completion,
//! transaction ordering, recovery, task outcomes, and workspace protection
//! (`project/instrukt/spec/feature/work/dependencies-and-holds`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use instrukt_core::config::{
    AgentSelection, Env, GLOBAL_SCHEMA_VERSION, NativeCapabilities, PROJECT_SCHEMA_VERSION,
    RuntimeDeclaration, install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_core::state_db::StateDb;
use instrukt_runner::interfaces::{
    AcceptedDispatch, CatchUp, Claimant, Claims as _, CronExpr, DeliveredRemains,
    DispatchReservation, Lane, ProjectRef, Reflection as _, SessionBinding, SessionBindings as _,
    TaskFirings as _, TaskRunReservationRequest, TaskSchedule, TaskTimingBasis, TodoKind,
    TodoWorkspaceOwnership as _, TodoWorktree, WorktreeReclamation as _, WorktreeStanding,
};
use instrukt_runtime::{
    Capability, Conversation, DeliveryRealization, DispatchError, ExecutionRootMode,
    ExecutionRootStatus, ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeFactory,
    RuntimeRegistry, RuntimeStart, SelectionOperation, SendEvidence, Thread, TurnFile,
};
use instrukt_todos::evidence::{
    ApprovalGate, ListedResources, TaskResult, TodoStatus, WorkEvidence as _, artifact_names,
};
use instrukt_todos::work::{
    CreateRequest, Selection, StampRequest, TodoAddress, TodoId, TodoRecord, UpdateRequest, Work,
    WorkError,
};
use instrukt_todos::workflow::authorized_task_plan;
use jiff::Timestamp;

type MidOpHook = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// Test `RuntimeAdapter` whose `read_state` invokes a one-shot callback right
/// after `apply_update` passes session-level checks and immediately before
/// `Session::write_change` opens `Store::write`, allowing deterministic
/// writer-boundary race proofs without sleeps or production hooks.
struct InterleavingAdapter {
    on_read_state: MidOpHook,
}

impl CallerIdentityLookup for InterleavingAdapter {
    fn lookup_caller(&self, _env: &Env) -> Option<CallerIdentity> {
        None
    }

    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }
}

impl RuntimeAdapter for InterleavingAdapter {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }

    fn provider_snapshot(&self, _home: &Home) -> Result<ProviderSnapshot, RuntimeError> {
        Err(RuntimeError::UnknownRuntime("stub".into()))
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
        _request: &RuntimeStart,
        _existing: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError> {
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }

    fn accepted_start(&self, _request: &RuntimeStart) -> Result<bool, RuntimeError> {
        Ok(false)
    }

    fn create_thread(
        &self,
        _request: &RuntimeStart,
        _files: &[TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }

    fn verify_start(&self, _request: &RuntimeStart, _thread: &Thread) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn verify_placement(
        &self,
        _request: &RuntimeStart,
        _thread: &Thread,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn verify_thread_project(
        &self,
        _checkout: &Path,
        _thread: &Thread,
        _key: Option<&str>,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn execution_root(
        &self,
        _root: &Path,
        _mode: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, RuntimeError> {
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }

    fn delivery_realization(&self) -> DeliveryRealization {
        DeliveryRealization::Queued
    }

    fn supports(&self, _capability: Capability) -> bool {
        false
    }

    fn observe_send(
        &self,
        _session: &SessionRef,
        _text: &str,
        _command_id: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError> {
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }

    fn list(&self, _checkout: &Path) -> Result<Vec<Thread>, RuntimeError> {
        Ok(Vec::new())
    }

    fn dispatch_send(
        &self,
        _session: &SessionRef,
        _command_id: &str,
        _text: &str,
        _files: &[TurnFile],
        _before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        Err(DispatchError::BeforeWrite(RuntimeError::UnknownRuntime(
            "stub".into(),
        )))
    }

    fn send(&self, _session: &SessionRef, _text: &str) -> Result<(), RuntimeError> {
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }

    fn read_state(&self, _session: &SessionRef) -> Result<Thread, RuntimeError> {
        if let Ok(mut guard) = self.on_read_state.lock()
            && let Some(hook) = guard.take()
        {
            hook();
        }
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }

    fn read_conversation(&self, _session: &SessionRef) -> Result<Conversation, RuntimeError> {
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }
}

struct InterleavingFactory {
    on_read_state: MidOpHook,
}

impl RuntimeFactory for InterleavingFactory {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }

    fn create(&self, _env: &Env) -> Arc<dyn RuntimeAdapter> {
        Arc::new(InterleavingAdapter {
            on_read_state: Arc::clone(&self.on_read_state),
        })
    }
}

struct SyntheticCaller {
    session: SessionRef,
}

impl CallerIdentityLookup for SyntheticCaller {
    fn lookup_caller(&self, _env: &Env) -> Option<CallerIdentity> {
        Some(CallerIdentity {
            session: self.session.clone(),
            agent: None,
        })
    }

    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    home: Home,
    project: ProjectRef,
    head: CommitSha,
    clock: Arc<Mutex<Timestamp>>,
}

impl Fixture {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        static RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
            name: "t3",
            purges_threads: false,
            worktree_create: true,
            worktree_attach: true,
            cold_text_source: true,
            link: false,
            notify: false,
            unattended_agent_selection: false,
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

        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().join("home"));
        fsx::create_dir_all(home.root())?;
        fsx::write(
            home.root().join("instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n"
            ),
        )?;

        let root = dir.path().join("project");
        fsx::create_dir_all(&root)?;
        git::run(&root, ["init", "-q", "-b", "main"])?;
        git::run(&root, ["config", "user.name", "Developer"])?;
        git::run(&root, ["config", "user.email", "dev@example.test"])?;
        fsx::write(
            root.join("instrukt.yaml"),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: true}}\ngithub: {{repository: demo/repo}}\n"
            ),
        )?;
        git::run(&root, ["add", "instrukt.yaml"])?;
        git::run(&root, ["commit", "-qm", "initial project"])?;
        let origin = dir.path().join("origin.git");
        fsx::create_dir_all(&origin)?;
        git::run(&origin, ["init", "--bare", "-q", "-b", "main"])?;
        git::run(
            &root,
            ["remote", "add", "origin", origin.to_string_lossy().as_ref()],
        )?;
        git::run(&root, ["push", "-qu", "origin", "main"])?;
        let head = CommitSha::parse(git::run(&root, ["rev-parse", "HEAD"])?.trim())?;
        let project = ProjectRef {
            slug: ProjectSlug::parse("demo")?,
            root,
        };
        let clock = Arc::new(Mutex::new("2026-12-17T12:00:00Z".parse::<Timestamp>()?));
        Ok(Self {
            _dir: dir,
            home,
            project,
            head,
            clock,
        })
    }

    fn work(&self) -> Work {
        self.work_with_env(Env::default())
    }

    fn work_as(&self, session: &SessionRef) -> Work {
        let env = Env::default().with_caller(&SyntheticCaller {
            session: session.clone(),
        });
        self.work_with_env(env)
    }

    fn work_as_with_hook(&self, session: &SessionRef, hook: MidOpHook) -> Work {
        let env = Env::default().with_caller(&SyntheticCaller {
            session: session.clone(),
        });
        let registry = RuntimeRegistry::new().with(Arc::new(InterleavingFactory {
            on_read_state: hook,
        }));
        self.work_with_env_and_registry(env, registry)
    }

    fn work_with_env(&self, env: Env) -> Work {
        self.work_with_env_and_registry(env, RuntimeRegistry::default())
    }

    fn work_with_env_and_registry(&self, env: Env, registry: RuntimeRegistry) -> Work {
        let clock = Arc::clone(&self.clock);
        Work::new(
            self.home.clone(),
            env,
            Arc::new(move || {
                clock
                    .lock()
                    .map(|guard| *guard)
                    .unwrap_or(Timestamp::UNIX_EPOCH)
            }),
            registry,
        )
    }

    fn create(
        &self,
        work: &Work,
        slug: &str,
        kind: TodoKind,
        group: Option<&str>,
        after: &[&str],
    ) -> Result<TodoRecord, Box<dyn std::error::Error>> {
        let outcome = work.create(
            &self.project,
            CreateRequest {
                slug: TodoSlug::parse(slug)?,
                content: format!("Intent for {slug}."),
                kind,
                icebox: false,
                after: after
                    .iter()
                    .map(|s| TodoSlug::parse(s))
                    .collect::<Result<Vec<_>, _>>()?,
                group: group.map(TodoSlug::parse).transpose()?,
                schedule: None,
                catch_up: None,
                human_involved: Some(false),
                hold: None,
            },
        )?;
        Ok(outcome.value)
    }

    fn create_task(
        &self,
        work: &Work,
        slug: &str,
        group: &str,
        schedule: TaskSchedule,
    ) -> Result<TodoRecord, Box<dyn std::error::Error>> {
        let outcome = work.create(
            &self.project,
            CreateRequest {
                slug: TodoSlug::parse(slug)?,
                content: format!("Task intent for {slug}."),
                kind: TodoKind::Task,
                icebox: false,
                after: Vec::new(),
                group: Some(TodoSlug::parse(group)?),
                schedule: Some(schedule),
                catch_up: Some(CatchUp::Once),
                human_involved: Some(false),
                hold: None,
            },
        )?;
        Ok(outcome.value)
    }

    fn record_by_id(
        &self,
        work: &Work,
        id: &TodoId,
    ) -> Result<TodoRecord, Box<dyn std::error::Error>> {
        work.recorded_work(&self.project)?
            .records
            .into_iter()
            .find(|r| &r.id == id)
            .ok_or_else(|| format!("missing todo {id}").into())
    }

    fn exact_view(
        &self,
        work: &Work,
        record: &TodoRecord,
    ) -> Result<instrukt_todos::work::TodoView, Box<dyn std::error::Error>> {
        let addr = TodoAddress::exact(record);
        Ok(work.show(&self.project, &addr)?)
    }

    fn pending_reflection(&self, id: &TodoId) -> Result<bool, Box<dyn std::error::Error>> {
        let db = StateDb::open(&self.home)?;
        let pending: i64 = db.conn().query_row(
            "SELECT pending FROM reflections WHERE todo_id = ?1",
            [id.as_str()],
            |row| row.get(0),
        )?;
        Ok(pending != 0)
    }

    fn run_task_to_success(
        &self,
        group_slug: &str,
        task_slug: &str,
        session_id: &str,
        schedule: TaskSchedule,
    ) -> Result<(TodoRecord, TodoRecord), Box<dyn std::error::Error>> {
        let human_work = self.work();
        let occurrence: Timestamp = "2026-12-17T12:00:00Z".parse()?;
        let role = RoleName::parse("task-preparer")?;
        let preparer: SessionRef = session_id.parse()?;
        let agent_work = self.work_as(&preparer);
        let holder = self.create(&human_work, group_slug, TodoKind::Change, None, &[])?;
        let task = self.create_task(&human_work, task_slug, group_slug, schedule.clone())?;
        agent_work.write_artifact(
            &self.project,
            &task.slug,
            artifact_names::TASK_PLAN,
            "Run the prepared command once.",
        )?;
        human_work.stamp(
            &self.project,
            &task.slug,
            &StampRequest::Approval {
                gate: ApprovalGate::Task,
                session: None,
                reasoning: None,
            },
            &self.project.root,
            None,
        )?;
        let evidence = instrukt_todos::evidence::WorkEvidence::evidence(
            &human_work,
            &self.project,
            &task.slug,
        )?
        .ok_or("missing task evidence")?;
        let plan = authorized_task_plan(&evidence).ok_or("task plan not authorized")?;
        human_work.reserve_task_run(
            &self.project,
            &task.slug,
            &TaskRunReservationRequest {
                occurrence,
                writer: preparer.clone(),
                role,
                plan,
                timing_basis: TaskTimingBasis::from_schedule(Some(&schedule)),
            },
        )?;
        human_work.record_firing_started(&self.project, &task.slug, occurrence, &preparer)?;
        agent_work.stamp(
            &self.project,
            &task.slug,
            &StampRequest::TaskOutcome {
                result: TaskResult::Success,
                reason: None,
                occurrence: Some(occurrence),
            },
            &self.project.root,
            None,
        )?;
        Ok((
            self.record_by_id(&human_work, &task.id)?,
            self.record_by_id(&human_work, &holder.id)?,
        ))
    }

    fn bind_orchestrator(
        &self,
        work: &Work,
        slug: &TodoSlug,
        session_id: &str,
        worktree: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let orch_role = RoleName::parse("todo-orchestrator")?;
        work.record_claim(&self.project, slug, &Claimant::Runner)?;
        let key = match work.reserve_dispatch(&self.project, slug, &orch_role, &Lane::Work)? {
            DispatchReservation::Start { key, .. } => key,
            _ => return Err("expected start reservation".into()),
        };
        let session: SessionRef = session_id.parse()?;
        work.record_dispatch(
            &self.project,
            slug,
            &AcceptedDispatch {
                role: orch_role,
                key: key.clone(),
                binding: SessionBinding {
                    session,
                    key,
                    worktree: Some(worktree.to_path_buf()),
                    title: None,
                },
            },
        )?;
        Ok(())
    }
}

#[test]
fn attachment_before_last_delivery_blocks_holder_completion()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    // Order A: attachment wins before last sibling delivery -> new child blocks completion.
    let group_a = f.create(&work, "group-a", TodoKind::Change, None, &[])?;
    let a1 = f.create(&work, "a1", TodoKind::Change, Some("group-a"), &[])?;
    let late = f.create(&work, "late", TodoKind::Change, None, &["group-a"])?;

    // Detach prerequisite and attach `late` to `group-a` before delivering `a1`.
    work.update(
        &f.project,
        &late.slug,
        UpdateRequest {
            group: Some(Some(group_a.slug.clone())),
            after: Some(Vec::new()),
            ..UpdateRequest::default()
        },
        None,
    )?;

    work.deliver(&f.project, &a1.slug, &f.head)?;
    let holder_mid = f.record_by_id(&work, &group_a.id)?;
    assert_eq!(holder_mid.status, TodoStatus::StructuralHolder);
    let holder_rev_before = holder_mid.revision;
    let late_rev_before = f.record_by_id(&work, &late.id)?.revision;

    // Delivering `late` completes both `late` and `group-a`, each advancing once.
    work.deliver(&f.project, &late.slug, &f.head)?;
    let late_after = f.record_by_id(&work, &late.id)?;
    let holder_after = f.record_by_id(&work, &group_a.id)?;
    assert_eq!(late_after.status, TodoStatus::Delivered);
    assert_eq!(late_after.revision, late_rev_before + 1);
    assert_eq!(holder_after.status, TodoStatus::Delivered);
    assert_eq!(holder_after.revision, holder_rev_before + 1);
    assert_eq!(holder_after.delivery, None);
    assert!(f.pending_reflection(&group_a.id)?);
    assert_eq!(
        f.exact_view(&work, &holder_after)?.record.status,
        TodoStatus::Delivered
    );
    Ok(())
}

#[test]
fn concurrent_delivery_before_stale_attachment_refuses_in_transaction()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    // Order B: attacher reads `group-b` while still open (passing session-level
    // `live_ref` and `join_group`), then a concurrent delivery completes `group-b`
    // immediately before `Session::write_change` opens `Store::write`. Because
    // `dep-b` already had `after: [group-b]`, this also proves `new_memberships`
    // checks prior `group` independently of `after` and hits the transaction-level
    // `Delivered` refusal.
    let group_b = f.create(&work, "group-b", TodoKind::Change, None, &[])?;
    let b1 = f.create(&work, "b1", TodoKind::Change, Some("group-b"), &[])?;
    let dep_b = f.create(&work, "dep-b", TodoKind::Change, None, &["group-b"])?;
    let dep_b_before = f.record_by_id(&work, &dep_b.id)?;
    let race_b_fired = Arc::new(AtomicBool::new(false));
    let race_b_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let hook_b: MidOpHook = {
        let other_work = f.work();
        let project = f.project.clone();
        let b1_slug = b1.slug.clone();
        let head = f.head.clone();
        let fired = Arc::clone(&race_b_fired);
        let err_slot = Arc::clone(&race_b_err);
        Arc::new(Mutex::new(Some(Box::new(move || {
            fired.store(true, Ordering::SeqCst);
            if let Err(err) = other_work.deliver(&project, &b1_slug, &head)
                && let Ok(mut slot) = err_slot.lock()
            {
                *slot = Some(err.to_string());
            }
        }))))
    };
    let attacher_b: SessionRef = "t3:attacher-order-b".parse()?;
    let racing_work_b = f.work_as_with_hook(&attacher_b, hook_b);
    let err_b = racing_work_b.update(
        &f.project,
        &dep_b.slug,
        UpdateRequest {
            group: Some(Some(group_b.slug.clone())),
            after: Some(Vec::new()),
            ..UpdateRequest::default()
        },
        None,
    );
    assert!(race_b_fired.load(Ordering::SeqCst));
    assert_eq!(race_b_err.lock().unwrap().as_deref(), None);
    match err_b {
        Err(WorkError::Refused(msg)) => {
            assert!(
                msg.contains("is delivered; a completed group admits no new members"),
                "expected transaction-level delivered-group refusal, got: {msg}"
            );
        }
        other => return Err(format!("expected WorkError::Refused, got: {other:?}").into()),
    }
    assert_eq!(f.record_by_id(&work, &dep_b.id)?, dep_b_before);
    assert_eq!(
        f.record_by_id(&work, &group_b.id)?.status,
        TodoStatus::Delivered
    );
    Ok(())
}

#[test]
fn concurrent_qualifying_holder_before_attachment_refuses_in_transaction()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    // Concurrent qualifying holder: attacher reads `group-q` open with active `q1`;
    // right before `write_change`, `q1` delivers while `group-q` remains in its
    // `StructuralHolder` status (so the generic `referenced` status check passes),
    // leaving `write_change`'s `pre_qualifying` check as the sole refusal.
    let group_q = f.create(&work, "group-q", TodoKind::Change, None, &[])?;
    let q1 = f.create(&work, "q1", TodoKind::Change, Some("group-q"), &[])?;
    let dep_q = f.create(&work, "dep-q", TodoKind::Change, None, &["group-q"])?;
    let dep_q_before = f.record_by_id(&work, &dep_q.id)?;
    let race_q_fired = Arc::new(AtomicBool::new(false));
    let race_q_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let hook_q: MidOpHook = {
        let other_work = f.work();
        let home = f.home.clone();
        let project = f.project.clone();
        let q1_slug = q1.slug.clone();
        let group_q_id = group_q.id.clone();
        let head = f.head.clone();
        let fired = Arc::clone(&race_q_fired);
        let err_slot = Arc::clone(&race_q_err);
        Arc::new(Mutex::new(Some(Box::new(move || {
            fired.store(true, Ordering::SeqCst);
            let step = (|| -> Result<(), Box<dyn std::error::Error>> {
                other_work.deliver(&project, &q1_slug, &head)?;
                let db = StateDb::open(&home)?;
                db.conn().execute(
                    "UPDATE todos SET status = 'structural_holder' WHERE id = ?1",
                    [group_q_id.as_str()],
                )?;
                db.conn().execute(
                    "UPDATE reflections SET pending = 0 WHERE todo_id = ?1",
                    [group_q_id.as_str()],
                )?;
                Ok(())
            })();
            if let Err(err) = step
                && let Ok(mut slot) = err_slot.lock()
            {
                *slot = Some(err.to_string());
            }
        }))))
    };
    let attacher_q: SessionRef = "t3:attacher-qualifying".parse()?;
    let racing_work_q = f.work_as_with_hook(&attacher_q, hook_q);
    let attach_qualifying = racing_work_q.update(
        &f.project,
        &dep_q.slug,
        UpdateRequest {
            group: Some(Some(group_q.slug.clone())),
            after: Some(Vec::new()),
            ..UpdateRequest::default()
        },
        None,
    );
    assert!(race_q_fired.load(Ordering::SeqCst));
    assert_eq!(race_q_err.lock().unwrap().as_deref(), None);
    match attach_qualifying {
        Err(WorkError::Refused(msg)) => {
            assert!(
                msg.contains("has already completed through its delivered children"),
                "expected transaction-level qualifying-holder refusal, got: {msg}"
            );
        }
        other => return Err(format!("expected WorkError::Refused, got: {other:?}").into()),
    }
    assert_eq!(
        f.record_by_id(&work, &group_q.id)?.status,
        TodoStatus::StructuralHolder
    );
    assert_eq!(f.record_by_id(&work, &dep_q.id)?, dep_q_before);
    assert!(!f.pending_reflection(&group_q.id)?);
    Ok(())
}

#[test]
fn failed_documentation_transfer_rolls_back_propagated_holder_completion()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    // Whole-transaction rollback after holder propagation: moving `x2` out of
    // `group-x` (leaving only delivered `x1`) into active `new-parent` passes all
    // session checks and runs `complete_holders_in_tx` inside `write_change`, then
    // fails during `transfer_documentation` because `new-parent` has an
    // unrewritable pending doc carrier. The aborted transaction must roll back
    // `group-x`'s propagated `Delivered` transition, revision bump, and pending
    // reflection atomically.
    let group_x = f.create(&work, "group-x", TodoKind::Change, None, &[])?;
    let x1 = f.create(&work, "x1", TodoKind::Change, Some("group-x"), &[])?;
    let x2 = f.create(&work, "x2", TodoKind::Change, Some("group-x"), &[])?;
    let new_parent = f.create(&work, "new-parent", TodoKind::Change, None, &[])?;
    work.deliver(&f.project, &x1.slug, &f.head)?;
    {
        let db = StateDb::open(&f.home)?;
        db.conn().execute(
            "UPDATE reflections SET pending = 0 WHERE todo_id = ?1",
            [group_x.id.as_str()],
        )?;
    }
    let unrewritable = f.project.root.join("docs/project/spec/unrewritable.md");
    fsx::create_dir_all(unrewritable.parent().ok_or("missing parent")?)?;
    fsx::write(
        &unrewritable,
        "---\n{description: unrewritable, delivered_by: [new-parent]}\n---\nbody\n",
    )?;
    let group_x_before = f.record_by_id(&work, &group_x.id)?;
    let x2_before = f.record_by_id(&work, &x2.id)?;
    let new_parent_before = f.record_by_id(&work, &new_parent.id)?;

    let transfer_failed = work.update(
        &f.project,
        &x2.slug,
        UpdateRequest {
            group: Some(Some(new_parent.slug.clone())),
            ..UpdateRequest::default()
        },
        None,
    );
    match transfer_failed {
        Err(WorkError::Refused(msg)) => {
            assert!(
                msg.contains("its pending documentation cannot move"),
                "expected transfer_documentation refusal after propagation, got: {msg}"
            );
        }
        other => return Err(format!("expected WorkError::Refused, got: {other:?}").into()),
    }
    assert_eq!(f.record_by_id(&work, &group_x.id)?, group_x_before);
    assert_eq!(f.record_by_id(&work, &x2.id)?, x2_before);
    assert_eq!(f.record_by_id(&work, &new_parent.id)?, new_parent_before);
    assert!(!f.pending_reflection(&group_x.id)?);
    Ok(())
}

#[test]
fn withdrawing_last_unfinished_sibling_completes_holder() -> Result<(), Box<dyn std::error::Error>>
{
    let f = Fixture::new()?;
    let work = f.work();

    let h1 = f.create(&work, "h1", TodoKind::Change, None, &[])?;
    let c1 = f.create(&work, "c1", TodoKind::Change, Some("h1"), &[])?;
    let c2 = f.create(&work, "c2", TodoKind::Change, Some("h1"), &[])?;
    work.deliver(&f.project, &c1.slug, &f.head)?;
    let h1_rev = f.record_by_id(&work, &h1.id)?.revision;
    work.remove(&f.project, &c2.slug)?;
    let h1_done = f.record_by_id(&work, &h1.id)?;
    assert_eq!(h1_done.status, TodoStatus::Delivered);
    assert_eq!(h1_done.revision, h1_rev + 1);
    assert!(f.pending_reflection(&h1.id)?);
    Ok(())
}

#[test]
fn restoring_child_after_closure_detaches_from_delivered_holder()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    let h1 = f.create(&work, "h1", TodoKind::Change, None, &[])?;
    let c1 = f.create(&work, "c1", TodoKind::Change, Some("h1"), &[])?;
    let c2 = f.create(&work, "c2", TodoKind::Change, Some("h1"), &[])?;
    work.deliver(&f.project, &c1.slug, &f.head)?;
    work.remove(&f.project, &c2.slug)?;
    let h1_done = f.record_by_id(&work, &h1.id)?;
    assert_eq!(h1_done.status, TodoStatus::Delivered);

    let restored_c2 = work.reactivate(&f.project, c2.id.as_str())?.value;
    assert_eq!(restored_c2.status, TodoStatus::Active);
    assert_eq!(restored_c2.group, None);
    assert_eq!(f.record_by_id(&work, &h1.id)?, h1_done);
    Ok(())
}

#[test]
fn withdrawing_every_child_leaves_holder_open() -> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    let h2 = f.create(&work, "h2", TodoKind::Change, None, &[])?;
    let d1 = f.create(&work, "d1", TodoKind::Change, Some("h2"), &[])?;
    let d2 = f.create(&work, "d2", TodoKind::Change, Some("h2"), &[])?;
    work.remove(&f.project, &d1.slug)?;
    work.remove(&f.project, &d2.slug)?;
    assert_eq!(
        f.record_by_id(&work, &h2.id)?.status,
        TodoStatus::StructuralHolder
    );
    Ok(())
}

#[test]
fn restoring_child_before_closure_preserves_group_membership()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    let h2 = f.create(&work, "h2", TodoKind::Change, None, &[])?;
    let d1 = f.create(&work, "d1", TodoKind::Change, Some("h2"), &[])?;
    let d2 = f.create(&work, "d2", TodoKind::Change, Some("h2"), &[])?;
    work.remove(&f.project, &d1.slug)?;
    work.remove(&f.project, &d2.slug)?;

    let restored_d1 = work.reactivate(&f.project, d1.id.as_str())?.value;
    assert_eq!(restored_d1.status, TodoStatus::Active);
    assert_eq!(restored_d1.group.as_ref().map(|g| &g.id), Some(&h2.id));
    Ok(())
}

#[test]
fn reactivating_withdrawn_holder_with_all_delivered_children_completes_in_one_revision()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    let h3 = f.create(&work, "h3", TodoKind::Change, None, &[])?;
    let e1 = f.create(&work, "e1", TodoKind::Change, Some("h3"), &[])?;
    work.remove(&f.project, &h3.slug)?;
    work.deliver(&f.project, &e1.slug, &f.head)?;
    let h3_removed_rev = f.record_by_id(&work, &h3.id)?.revision;

    let h3_reactivated = work.reactivate(&f.project, h3.id.as_str())?.value;
    assert_eq!(h3_reactivated.status, TodoStatus::Delivered);
    assert_eq!(h3_reactivated.revision, h3_removed_rev + 1);
    assert_eq!(f.record_by_id(&work, &h3.id)?.status, TodoStatus::Delivered);
    Ok(())
}

#[test]
fn ungrouping_last_unfinished_sibling_completes_holder() -> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    let h4 = f.create(&work, "h4", TodoKind::Change, None, &[])?;
    let g1 = f.create(&work, "g1", TodoKind::Change, Some("h4"), &[])?;
    let g2 = f.create(&work, "g2", TodoKind::Change, Some("h4"), &[])?;
    work.deliver(&f.project, &g1.slug, &f.head)?;
    let h4_rev = f.record_by_id(&work, &h4.id)?.revision;
    work.update(
        &f.project,
        &g2.slug,
        UpdateRequest {
            group: Some(None),
            ..UpdateRequest::default()
        },
        None,
    )?;
    let h4_done = f.record_by_id(&work, &h4.id)?;
    assert_eq!(h4_done.status, TodoStatus::Delivered);
    assert_eq!(h4_done.revision, h4_rev + 1);
    Ok(())
}

#[test]
fn reparenting_last_unfinished_sibling_completes_source_and_keeps_destination_open()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    let h5 = f.create(&work, "h5", TodoKind::Change, None, &[])?;
    let k1 = f.create(&work, "k1", TodoKind::Change, Some("h5"), &[])?;
    let k2 = f.create(&work, "k2", TodoKind::Change, Some("h5"), &[])?;
    let h6 = f.create(&work, "h6", TodoKind::Change, None, &[])?;
    let _m1 = f.create(&work, "m1", TodoKind::Change, Some("h6"), &[])?;
    work.deliver(&f.project, &k1.slug, &f.head)?;
    let h5_rev = f.record_by_id(&work, &h5.id)?.revision;
    work.update(
        &f.project,
        &k2.slug,
        UpdateRequest {
            group: Some(Some(h6.slug.clone())),
            ..UpdateRequest::default()
        },
        None,
    )?;
    let h5_done = f.record_by_id(&work, &h5.id)?;
    assert_eq!(h5_done.status, TodoStatus::Delivered);
    assert_eq!(h5_done.revision, h5_rev + 1);
    assert_eq!(
        f.record_by_id(&work, &h6.id)?.status,
        TodoStatus::StructuralHolder
    );
    Ok(())
}

#[test]
fn one_off_task_success_completes_parent_holder() -> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let occurrence: Timestamp = "2026-12-17T12:00:00Z".parse()?;
    let (task, holder) = f.run_task_to_success(
        "oneoff-group",
        "oneoff-task",
        "t3:task-preparer-oneoff",
        TaskSchedule::At(occurrence),
    )?;
    assert_eq!(task.status, TodoStatus::Delivered);
    assert_eq!(holder.status, TodoStatus::Delivered);
    assert_eq!(holder.delivery, None);
    Ok(())
}

#[test]
fn recurring_task_success_keeps_parent_holder_open() -> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let (task, holder) = f.run_task_to_success(
        "recurring-group",
        "recurring-task",
        "t3:task-preparer-recurring",
        TaskSchedule::Cron(CronExpr::parse("0 12 * * *")?),
    )?;
    assert_eq!(task.status, TodoStatus::Active);
    assert_eq!(holder.status, TodoStatus::StructuralHolder);
    Ok(())
}

#[test]
fn completed_holder_retains_workspace_exclusion_across_ownership_evidence_and_release()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    let holder_wt = f._dir.path().join("holder-ws-wt");
    let regular_wt = f._dir.path().join("regular-done-wt");
    fsx::create_dir_all(&holder_wt)?;
    fsx::create_dir_all(&regular_wt)?;

    let holder = f.create(&work, "holder-ws", TodoKind::Change, None, &[])?;
    let regular = f.create(&work, "regular-done", TodoKind::Change, None, &[])?;

    f.bind_orchestrator(&work, &holder.slug, "t3:holder-orch-1", &holder_wt)?;
    f.bind_orchestrator(&work, &regular.slug, "t3:regular-orch-1", &regular_wt)?;

    // Also populate `todos.branch` on the holder before splitting to verify both
    // `owns_branch` arms exclude a completed holder.
    {
        let db = StateDb::open(&f.home)?;
        db.conn().execute(
            "UPDATE todos SET branch = 'holder-ws/row-branch' WHERE id = ?1",
            [holder.id.as_str()],
        )?;
        db.conn().execute(
            "UPDATE todos SET branch = 'regular-done/row-branch' WHERE id = ?1",
            [regular.id.as_str()],
        )?;
    }

    // Split `holder-ws` into a child, then deliver both the child and `regular-done`.
    let child = f.create(&work, "ws-child", TodoKind::Change, Some("holder-ws"), &[])?;
    work.deliver(&f.project, &child.slug, &f.head)?;
    work.deliver(&f.project, &regular.slug, &f.head)?;

    let holder_after = f.record_by_id(&work, &holder.id)?;
    let regular_after = f.record_by_id(&work, &regular.id)?;
    assert_eq!(holder_after.status, TodoStatus::Delivered);
    assert_eq!(regular_after.status, TodoStatus::Delivered);
    assert!(!holder_after.bindings.is_empty());

    // Completed holder gains no workspace ownership, while genuine delivered work keeps it.
    assert!(!work.owns_worktree(&f.project.slug, &holder_wt)?);
    assert!(!work.owns_branch(&f.project.slug, "holder-ws/work")?);
    assert!(!work.owns_branch(&f.project.slug, "holder-ws/row-branch")?);
    assert!(work.owns_worktree(&f.project.slug, &regular_wt)?);
    assert!(work.owns_branch(&f.project.slug, "regular-done/work")?);
    assert!(work.owns_branch(&f.project.slug, "regular-done/row-branch")?);

    // `local_evidence` excludes completed holders and keeps genuinely delivered work.
    let listed = ListedResources {
        worktrees: vec![holder_wt.clone(), regular_wt.clone()],
        branches: vec![
            "holder-ws/work".to_owned(),
            "holder-ws/row-branch".to_owned(),
            "regular-done/work".to_owned(),
            "regular-done/row-branch".to_owned(),
        ],
    };
    let evidence = work.local_evidence(&f.project, &listed)?;
    let returned_ids: Vec<&TodoId> = evidence.iter().map(|e| &e.id).collect();
    assert!(!returned_ids.contains(&&holder.id));
    assert!(returned_ids.contains(&&regular.id));

    // `release_delivered` refuses a completed structural holder at its final eligibility read.
    let release = work.release_delivered(
        &f.project,
        &TodoWorktree {
            identity: holder.id.clone(),
            todo: holder.slug.clone(),
            revision: holder_after.revision,
            worktree: Some(holder_wt.clone()),
            branch: Some("holder-ws/work".to_owned()),
            standing: WorktreeStanding::Delivered(DeliveredRemains {
                worktree: true,
                local_branch: true,
                origin_branch: false,
            }),
        },
    );
    let err_msg = release.unwrap_err().to_string();
    assert!(
        err_msg.contains("is not a delivered todo here"),
        "expected completed-holder reclamation refusal, got: {err_msg}"
    );
    assert!(holder_wt.exists());
    Ok(())
}

#[test]
fn offline_catch_up_converges_locally_and_idle_passes_take_no_writer_lock()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    let holder = f.create(&work, "offline-group", TodoKind::Change, None, &[])?;
    let child = f.create(
        &work,
        "offline-child",
        TodoKind::Change,
        Some("offline-group"),
        &[],
    )?;
    let pre_rev = f.record_by_id(&work, &holder.id)?.revision;
    work.deliver(&f.project, &child.slug, &f.head)?;
    {
        let db = StateDb::open(&f.home)?;
        db.conn().execute(
            "UPDATE todos SET status = 'structural_holder', revision = ?2 WHERE id = ?1",
            instrukt_core::state_db::rusqlite::params![holder.id.as_str(), pre_rev as i64],
        )?;
        db.conn().execute(
            "UPDATE reflections SET pending = 0 WHERE todo_id = ?1",
            [holder.id.as_str()],
        )?;
    }

    // `begin_pass` converges qualifying open groups locally with no GitHub
    // credentials or network access.
    let _pass = work.begin_pass(&f.project)?;
    let converged = f.record_by_id(&work, &holder.id)?;
    assert_eq!(converged.status, TodoStatus::Delivered);
    assert_eq!(converged.revision, pre_rev + 1);
    assert!(f.pending_reflection(&holder.id)?);

    // Once converged, neither reads (`list`/`show`) nor an idle `begin_pass`
    // acquires the home writer lock.
    let _held_writer_lock = fsx::LockGuard::try_acquire(&f.home.writer_lock_file())?
        .ok_or("expected writer lock to be free")?;
    let delivered = work.list(&f.project, Selection::Delivered)?;
    assert!(delivered.entries.iter().any(|e| e.record.id == holder.id));
    let shown = f.exact_view(&work, &converged)?;
    assert_eq!(shown.record.status, TodoStatus::Delivered);
    let _idle_pass = work.begin_pass(&f.project)?;
    assert_eq!(
        f.record_by_id(&work, &holder.id)?.revision,
        converged.revision
    );
    Ok(())
}
