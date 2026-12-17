//! Focused isolated-store integration tests for structural-holder completion,
//! transaction ordering, recovery, task outcomes, and workspace protection
//! (`project/instrukt/spec/feature/work/dependencies-and-holds`).

use std::sync::{Arc, Mutex};

use instrukt_core::config::{
    Env, GLOBAL_SCHEMA_VERSION, NativeCapabilities, PROJECT_SCHEMA_VERSION, RuntimeDeclaration,
    install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_core::state_db::StateDb;
use instrukt_runner::interfaces::{
    CatchUp, CronExpr, ProjectRef, SessionBindings as _, TaskFirings as _,
    TaskRunReservationRequest, TaskSchedule, TaskTimingBasis, TodoKind,
};
use instrukt_todos::evidence::{ApprovalGate, TaskResult, TodoStatus, artifact_names};
use instrukt_todos::work::{
    CreateRequest, StampRequest, TodoAddress, TodoId, TodoRecord, UpdateRequest, Work,
};
use instrukt_todos::workflow::authorized_task_plan;
use jiff::Timestamp;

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

    fn work_with_env(&self, env: Env) -> Work {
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
            instrukt_runtime::RuntimeRegistry::default(),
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
}

#[test]
fn delivery_and_attachment_serialization_orders_and_rollback()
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

    // Order B: delivery wins first -> stale attachment (including through a
    // pre-existing `after` edge) is refused leaving both records untouched.
    let group_b = f.create(&work, "group-b", TodoKind::Change, None, &[])?;
    let b1 = f.create(&work, "b1", TodoKind::Change, Some("group-b"), &[])?;
    let dep_b = f.create(&work, "dep-b", TodoKind::Change, None, &["group-b"])?;
    work.deliver(&f.project, &b1.slug, &f.head)?;
    let group_b_done = f.record_by_id(&work, &group_b.id)?;
    assert_eq!(group_b_done.status, TodoStatus::Delivered);
    let dep_b_before = f.record_by_id(&work, &dep_b.id)?;

    let err = work.update(
        &f.project,
        &dep_b.slug,
        UpdateRequest {
            group: Some(Some(group_b.slug.clone())),
            after: Some(Vec::new()),
            ..UpdateRequest::default()
        },
        None,
    );
    assert!(err.is_err());
    assert_eq!(f.record_by_id(&work, &dep_b.id)?, dep_b_before);
    assert_eq!(f.record_by_id(&work, &group_b.id)?, group_b_done);

    // Still-open qualifying group (prior-version state before catch-up) also
    // refuses attachment through a pre-existing `after` edge.
    let group_q = f.create(&work, "group-q", TodoKind::Change, None, &[])?;
    let q1 = f.create(&work, "q1", TodoKind::Change, Some("group-q"), &[])?;
    let dep_q = f.create(&work, "dep-q", TodoKind::Change, None, &["group-q"])?;
    work.deliver(&f.project, &q1.slug, &f.head)?;
    {
        let db = StateDb::open(&f.home)?;
        db.conn().execute(
            "UPDATE todos SET status = 'structural_holder' WHERE id = ?1",
            [group_q.id.as_str()],
        )?;
        db.conn().execute(
            "UPDATE reflections SET pending = 0 WHERE todo_id = ?1",
            [group_q.id.as_str()],
        )?;
    }
    let group_q_before = f.record_by_id(&work, &group_q.id)?;
    let dep_q_before = f.record_by_id(&work, &dep_q.id)?;
    let attach_qualifying = work.update(
        &f.project,
        &dep_q.slug,
        UpdateRequest {
            group: Some(Some(group_q.slug.clone())),
            after: Some(Vec::new()),
            ..UpdateRequest::default()
        },
        None,
    );
    assert!(attach_qualifying.is_err());
    assert_eq!(f.record_by_id(&work, &group_q.id)?, group_q_before);
    assert_eq!(f.record_by_id(&work, &dep_q.id)?, dep_q_before);
    assert!(!f.pending_reflection(&group_q.id)?);

    // Refused grouped mutation rolls back atomically: moving `x2` out of
    // `group-x` would leave only delivered `x1`, but a cycle in `--after`
    // must abort the whole transaction without completing `group-x`.
    let group_x = f.create(&work, "group-x", TodoKind::Change, None, &[])?;
    let x1 = f.create(&work, "x1", TodoKind::Change, Some("group-x"), &[])?;
    let x2 = f.create(&work, "x2", TodoKind::Change, Some("group-x"), &[])?;
    let blocker = f.create(&work, "blocker", TodoKind::Change, None, &["x2"])?;
    work.deliver(&f.project, &x1.slug, &f.head)?;
    {
        let db = StateDb::open(&f.home)?;
        db.conn().execute(
            "UPDATE reflections SET pending = 0 WHERE todo_id = ?1",
            [group_x.id.as_str()],
        )?;
    }
    let group_x_before = f.record_by_id(&work, &group_x.id)?;
    let x2_before = f.record_by_id(&work, &x2.id)?;

    let cyclic = work.update(
        &f.project,
        &x2.slug,
        UpdateRequest {
            group: Some(None),
            after: Some(vec![blocker.slug.clone()]),
            ..UpdateRequest::default()
        },
        None,
    );
    assert!(cyclic.is_err());
    assert_eq!(f.record_by_id(&work, &group_x.id)?, group_x_before);
    assert_eq!(f.record_by_id(&work, &x2.id)?, x2_before);
    assert!(!f.pending_reflection(&group_x.id)?);
    Ok(())
}

#[test]
fn withdrawal_restoration_reparenting_and_ungrouping_lifecycle()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let work = f.work();

    // Withdrawal leaving only delivered siblings completes the holder.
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

    // Restoring `c2` after `h1` closed returns `c2` ungrouped while `h1` stays delivered.
    let restored_c2 = work.reactivate(&f.project, c2.id.as_str())?.value;
    assert_eq!(restored_c2.status, TodoStatus::Active);
    assert_eq!(restored_c2.group, None);
    assert_eq!(f.record_by_id(&work, &h1.id)?, h1_done);

    // Removing every child leaves the holder open (zero remaining members).
    let h2 = f.create(&work, "h2", TodoKind::Change, None, &[])?;
    let d1 = f.create(&work, "d1", TodoKind::Change, Some("h2"), &[])?;
    let d2 = f.create(&work, "d2", TodoKind::Change, Some("h2"), &[])?;
    work.remove(&f.project, &d1.slug)?;
    work.remove(&f.project, &d2.slug)?;
    assert_eq!(
        f.record_by_id(&work, &h2.id)?.status,
        TodoStatus::StructuralHolder
    );

    // Restoring a child before closure preserves unfinished membership.
    let restored_d1 = work.reactivate(&f.project, d1.id.as_str())?.value;
    assert_eq!(restored_d1.status, TodoStatus::Active);
    assert_eq!(restored_d1.group.as_ref().map(|g| &g.id), Some(&h2.id));

    // Reactivating a withdrawn holder whose children were all delivered while
    // it was withdrawn transitions it to Delivered with exactly one revision bump.
    let h3 = f.create(&work, "h3", TodoKind::Change, None, &[])?;
    let e1 = f.create(&work, "e1", TodoKind::Change, Some("h3"), &[])?;
    work.remove(&f.project, &h3.slug)?;
    work.deliver(&f.project, &e1.slug, &f.head)?;
    let h3_removed_rev = f.record_by_id(&work, &h3.id)?.revision;
    let h3_reactivated = work.reactivate(&f.project, h3.id.as_str())?.value;
    assert_eq!(h3_reactivated.status, TodoStatus::Delivered);
    assert_eq!(h3_reactivated.revision, h3_removed_rev + 1);
    assert_eq!(f.record_by_id(&work, &h3.id)?.status, TodoStatus::Delivered);

    // Ungrouping the only unfinished sibling completes the old group.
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

    // Reparenting the only unfinished sibling completes the source group while
    // keeping the destination group open.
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
fn one_off_and_recurring_task_outcomes_propagate_group_completion()
-> Result<(), Box<dyn std::error::Error>> {
    let f = Fixture::new()?;
    let human_work = f.work();
    let occurrence: Timestamp = "2026-12-17T12:00:00Z".parse()?;
    let role = RoleName::parse("task-preparer")?;

    let drive_task = |group_slug: &str,
                      task_slug: &str,
                      session_id: &str,
                      schedule: TaskSchedule|
     -> Result<(TodoRecord, TodoRecord), Box<dyn std::error::Error>> {
        let preparer: SessionRef = session_id.parse()?;
        let agent_work = f.work_as(&preparer);
        let holder = f.create(&human_work, group_slug, TodoKind::Change, None, &[])?;
        let task = f.create_task(&human_work, task_slug, group_slug, schedule.clone())?;
        agent_work.write_artifact(
            &f.project,
            &task.slug,
            artifact_names::TASK_PLAN,
            "Run the prepared command once.",
        )?;
        human_work.stamp(
            &f.project,
            &task.slug,
            &StampRequest::Approval {
                gate: ApprovalGate::Task,
                session: None,
                reasoning: None,
            },
            &f.project.root,
            None,
        )?;
        let evidence =
            instrukt_todos::evidence::WorkEvidence::evidence(&human_work, &f.project, &task.slug)?
                .ok_or("missing task evidence")?;
        let plan = authorized_task_plan(&evidence).ok_or("task plan not authorized")?;
        human_work.reserve_task_run(
            &f.project,
            &task.slug,
            &TaskRunReservationRequest {
                occurrence,
                writer: preparer.clone(),
                role: role.clone(),
                plan,
                timing_basis: TaskTimingBasis::from_schedule(Some(&schedule)),
            },
        )?;
        human_work.record_firing_started(&f.project, &task.slug, occurrence, &preparer)?;
        agent_work.stamp(
            &f.project,
            &task.slug,
            &StampRequest::TaskOutcome {
                result: TaskResult::Success,
                reason: None,
                occurrence: Some(occurrence),
            },
            &f.project.root,
            None,
        )?;
        Ok((
            f.record_by_id(&human_work, &task.id)?,
            f.record_by_id(&human_work, &holder.id)?,
        ))
    };

    // One-off task delivers on success and completes its structural holder.
    let (oneoff_task, oneoff_holder) = drive_task(
        "oneoff-group",
        "oneoff-task",
        "t3:task-preparer-oneoff",
        TaskSchedule::At(occurrence),
    )?;
    assert_eq!(oneoff_task.status, TodoStatus::Delivered);
    assert_eq!(oneoff_holder.status, TodoStatus::Delivered);
    assert_eq!(oneoff_holder.delivery, None);

    // Recurring task stays Active on success, keeping its structural holder open.
    let (recurring_task, recurring_holder) = drive_task(
        "recurring-group",
        "recurring-task",
        "t3:task-preparer-recurring",
        TaskSchedule::Cron(CronExpr::parse("0 12 * * *")?),
    )?;
    assert_eq!(recurring_task.status, TodoStatus::Active);
    assert_eq!(recurring_holder.status, TodoStatus::StructuralHolder);
    Ok(())
}
