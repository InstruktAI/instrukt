//! Integration tests for `state/activity.db` store semantics, hot-path lock
//! timeouts, schema version refusals, session attribution, and behavioral
//! extraction capture & completion (`project/instrukt/spec/feature/work/governed-activity`,
//! `project/instrukt/spec/feature/work/runtime-activity`).

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use instrukt_core::config::{
    AgentSelection, Env, GLOBAL_SCHEMA_VERSION, NativeCapabilities, RuntimeDeclaration,
    install_runtime_declarations,
};
use instrukt_core::fsx::{FsError, LockGuard};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_core::state_db::rusqlite::OpenFlags;
use instrukt_core::state_db::{Migration, Schema, Store, StoreDb, StoreError, StoreLock};
use instrukt_runner::interfaces::{
    AttributionScope, BehavioralCompletion, BehavioralExtraction as _, CaptureBudget,
    CaptureSummary, CaptureTarget, ExecutionCoverage, ExtractionFacts, SessionAttribution as _,
    SessionAttributionRecord,
};
use instrukt_runtime::behavioral::{
    ActivityBatch, ActivityPosition, BehavioralActivitySource, RuntimeAct, RuntimeActKind,
    RuntimeActStatus, SessionActivity,
};
use instrukt_runtime::cold_text::{SourceError, SourceIncarnation};
use instrukt_runtime::purge::ExecutionRevision;
use instrukt_runtime::{
    Capability, Conversation, DeliveryRealization, DispatchError, ExecutionRootMode,
    ExecutionRootStatus, ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeFactory,
    RuntimeRegistry, RuntimeStart, SelectionOperation, SendEvidence, Thread,
};
use instrukt_todos::activity::{
    ActionOutcome, ActivityStore, CaptureBatchWrite, CapturePositionUpdate, CapturedSessionRow,
    EntryScope, ExaminedFacts, ExaminedRevisionRow, GovernedAction, GovernedActionRow,
    RuntimeActRow, WorkBehavioralExtraction, WorkSessionAttribution,
};
use instrukt_todos::work::Clock;
use jiff::Timestamp;

type TestResult = Result<(), Box<dyn Error>>;

static TEST_RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
    name: "t3",
    purges_threads: true,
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
static TEST_RUNTIMES: [&RuntimeDeclaration; 1] = [&TEST_RUNTIME];

fn test_home() -> Result<(tempfile::TempDir, Home), Box<dyn Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    instrukt_core::fsx::create_dir_all(home.root())?;
    Ok((dir, home))
}

fn ts(s: &str) -> Result<Timestamp, Box<dyn Error>> {
    Ok(s.parse::<Timestamp>()?)
}

#[test]
fn append_commit_and_snapshot_read_work_under_contention() -> TestResult {
    let (_dir, home) = test_home()?;
    let project = ProjectSlug::parse("demo")?;

    let id = ActivityStore::append_governed(
        &home,
        &GovernedActionRow {
            occurred_at: ts("2026-12-08T08:00:00Z")?,
            machine_id: "m1".into(),
            session_id: Some("s1".into()),
            role: Some("builder".into()),
            human_involved: Some(false),
            scope: EntryScope::Project(project.clone()),
            eval_fingerprint: Some("sha256:abc".into()),
            action: GovernedAction::DocsGet,
            subject: Some("general/principle/stewardship".into()),
            outcome: ActionOutcome::Completed,
            code: None,
            result_ref: None,
        },
    )?;
    assert_eq!(id, 1);

    let batch_session = CapturedSessionRow {
        session_id: "s1".into(),
        source: "t3:src1".into(),
        incarnation: "inc1".into(),
        scope: EntryScope::Project(project),
        provider: Some("anthropic".into()),
        model: Some("claude-sonnet".into()),
        model_version: Some("5.5".into()),
        updated_at: ts("2026-12-08T08:01:00Z")?,
    };
    let act = RuntimeActRow {
        session_id: "s1".into(),
        native_item_id: "item-1".into(),
        kind: RuntimeActKind::CommandExecution,
        target: Some("git status".into()),
        status: RuntimeActStatus::Completed,
        exit_code: Some(0),
        occurred_at: ts("2026-12-08T08:00:30Z")?,
    };
    let rev = ExaminedRevisionRow {
        home: home.root().to_string_lossy().into_owned(),
        source: "t3:src1".into(),
        incarnation: "inc1".into(),
        session_id: "s1".into(),
        execution_revision: "rev-1".into(),
        facts: ExaminedFacts::Retained,
        examined_at: ts("2026-12-08T08:01:00Z")?,
    };
    let batch = CaptureBatchWrite {
        sessions: &[batch_session],
        acts: &[act.clone(), act],
        examined: &[rev],
        position: Some(CapturePositionUpdate {
            source: "t3:src1",
            incarnation: "inc1",
            position: "cursor-1",
            updated_at: ts("2026-12-08T08:01:00Z")?,
        }),
    };
    ActivityStore::commit_capture_batch(&home, &batch)?;
    // Committing the same batch again deduplicates on (session_id, native_item_id).
    ActivityStore::commit_capture_batch(&home, &batch)?;

    // Hold the activity lock exclusively and verify snapshot reads stay lock-free.
    let _lock = LockGuard::acquire(&home.activity_lock_file(), Duration::from_secs(1))?;
    let snap = ActivityStore::read_all(&home)?;
    assert_eq!(snap.governed_actions.len(), 1);
    assert_eq!(snap.captured_sessions.len(), 1);
    assert_eq!(snap.runtime_acts.len(), 1);
    assert_eq!(
        ActivityStore::capture_position(&home, "t3:src1", "inc1")?,
        Some("cursor-1".into())
    );
    let examined = ActivityStore::examined_revision(&home, home.root(), "t3:src1", "inc1", "s1")?
        .ok_or("missing examined revision row")?;
    assert_eq!(examined.execution_revision, "rev-1");
    assert_eq!(examined.facts, ExaminedFacts::Retained);
    Ok(())
}

#[test]
fn hot_store_times_out_within_bounded_window_and_uses_normal_sync() -> TestResult {
    let (_dir, home) = test_home()?;
    {
        let db = ActivityStore::open_hot(&home)?;
        let sync: i64 = db
            .conn()
            .pragma_query_value(None, "synchronous", |r| r.get(0))?;
        // SQLite PRAGMA synchronous: 0 = OFF, 1 = NORMAL, 2 = FULL.
        assert_eq!(sync, 1, "hot_store must set PRAGMA synchronous = NORMAL");
    }

    let _held = LockGuard::acquire(&home.activity_lock_file(), Duration::from_secs(1))?;
    let start = Instant::now();
    let err = match ActivityStore::open_hot(&home) {
        Ok(_) => return Err("expected lock timeout on held activity.lock".into()),
        Err(err) => err,
    };
    let elapsed = start.elapsed();
    assert!(
        matches!(err, StoreError::Lock(FsError::LockTimeout { .. })),
        "expected lock timeout, got {err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "hot_store waited {elapsed:?}, expected bounded ~250ms timeout"
    );
    Ok(())
}

#[test]
fn activity_store_refuses_newer_older_and_behind_versions_without_mutating() -> TestResult {
    let (_dir, home) = test_home()?;
    instrukt_core::fsx::create_dir_all(home.state_dir())?;
    let db_file = home.activity_db_file();
    let rw = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
    {
        let conn = instrukt_core::fsx::open_database(&db_file, rw)?;
        conn.pragma_update(None, "user_version", 99_u32)?;
    }
    let before = std::fs::read(&db_file)?;
    let err = match ActivityStore::open_hot(&home) {
        Ok(_) => return Err("expected StoreError::Newer".into()),
        Err(err) => err,
    };
    assert!(
        matches!(
            err,
            StoreError::Newer {
                found: 99,
                known: 1,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(std::fs::read(&db_file)?, before);

    // Verify Older and Behind with synthetic v2/v3 schemas on the same file.
    let v3_schema = Schema {
        baseline: Schema::baseline(2),
        create: "CREATE TABLE t (id INTEGER PRIMARY KEY);",
        migrations: &[Migration::Sql("CREATE TABLE t2 (id INTEGER PRIMARY KEY);")],
    };
    let v3_store = Store {
        name: "synthetic activity",
        file: db_file.clone(),
        lock: StoreLock::Exclusive(home.activity_lock_file(), Duration::from_millis(250)),
        schema: v3_schema,
    };
    {
        let conn = instrukt_core::fsx::open_database(&db_file, rw)?;
        conn.pragma_update(None, "user_version", 1_u32)?;
    }
    let older = match StoreDb::open(&v3_store) {
        Ok(_) => return Err("expected StoreError::Older".into()),
        Err(err) => err,
    };
    assert!(
        matches!(
            older,
            StoreError::Older {
                found: 1,
                baseline: 2,
                ..
            }
        ),
        "{older:?}"
    );

    {
        let conn = instrukt_core::fsx::open_database(&db_file, rw)?;
        conn.pragma_update(None, "user_version", 2_u32)?;
    }
    let behind = match StoreDb::open(&v3_store) {
        Ok(_) => return Err("expected StoreError::Behind".into()),
        Err(err) => err,
    };
    assert!(
        matches!(
            behind,
            StoreError::Behind {
                found: 2,
                known: 3,
                ..
            }
        ),
        "{behind:?}"
    );
    Ok(())
}

#[test]
fn session_attribution_records_metadata_without_touching_governed_actions_and_drops_on_contention()
-> TestResult {
    let (_dir, home) = test_home()?;
    let sink = WorkSessionAttribution::new(home.clone());

    let rec = SessionAttributionRecord {
        session: SessionRef::parse("t3:sess-1")?,
        attributed_at: ts("2026-12-08T09:00:00Z")?,
        role: RoleName::parse("builder")?,
        provider: Some("anthropic".into()),
        model: Some("claude-sonnet-5-5".into()),
        model_version: None,
        scope: AttributionScope::Project(ProjectSlug::parse("demo")?),
        eval_fingerprint: Some("sha256:fp1".into()),
    };
    sink.record(&rec);

    let snap = ActivityStore::read_all(&home)?;
    assert_eq!(snap.governed_actions.len(), 0);
    assert_eq!(snap.session_attributions.len(), 1);
    assert_eq!(snap.session_attributions[0].session_id, "t3:sess-1");
    assert_eq!(snap.session_attributions[0].role, "builder");
    assert_eq!(
        snap.session_attributions[0].model.as_deref(),
        Some("claude-sonnet-5-5")
    );

    // Hold activity.lock exclusively: best-effort record must drop cleanly without panicking.
    let _held = LockGuard::acquire(&home.activity_lock_file(), Duration::from_secs(1))?;
    let rec2 = SessionAttributionRecord {
        session: SessionRef::parse("t3:sess-blocked")?,
        ..rec
    };
    sink.record(&rec2);

    // Previous row remains intact; blocked write was dropped cleanly.
    let snap2 = ActivityStore::read_all(&home)?;
    assert_eq!(snap2.session_attributions.len(), 1);
    assert_eq!(snap2.governed_actions.len(), 0);
    Ok(())
}

#[derive(Clone)]
struct FakeSource {
    identity: String,
    batches: Vec<ActivityBatch>,
}

impl BehavioralActivitySource for FakeSource {
    fn source_identity(&self) -> &str {
        &self.identity
    }

    fn read_changes(
        &self,
        _checkouts: &[PathBuf],
        after: Option<&ActivityPosition>,
        _limit: usize,
    ) -> Result<ActivityBatch, SourceError> {
        let idx = after
            .and_then(|pos| pos.as_str().parse::<usize>().ok())
            .unwrap_or(0);
        if let Some(batch) = self.batches.get(idx) {
            Ok(batch.clone())
        } else {
            Ok(ActivityBatch {
                incarnation: self
                    .batches
                    .last()
                    .map(|b| b.incarnation.clone())
                    .unwrap_or_else(|| SourceIncarnation::new("inc-1".into())),
                sessions: Vec::new(),
                next_position: after
                    .cloned()
                    .unwrap_or_else(|| ActivityPosition("0".into())),
                more: false,
            })
        }
    }
}

struct FakeBehavioralAdapter {
    source: FakeSource,
}

impl CallerIdentityLookup for FakeBehavioralAdapter {
    fn lookup_caller(&self, _env: &Env) -> Option<CallerIdentity> {
        None
    }
    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }
}

impl RuntimeAdapter for FakeBehavioralAdapter {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn behavioral_activity_source(
        &self,
        _home: &Home,
        _env: &Env,
    ) -> Result<Box<dyn BehavioralActivitySource>, RuntimeError> {
        Ok(Box::new(self.source.clone()))
    }
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::BehavioralActivity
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
        _files: &[instrukt_runtime::TurnFile],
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
        _files: &[instrukt_runtime::TurnFile],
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
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }
    fn read_conversation(&self, _session: &SessionRef) -> Result<Conversation, RuntimeError> {
        Err(RuntimeError::UnknownRuntime("stub".into()))
    }
}

struct FakeBehavioralFactory {
    source: FakeSource,
}

impl RuntimeFactory for FakeBehavioralFactory {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn create(&self, _env: &Env) -> Arc<dyn RuntimeAdapter> {
        Arc::new(FakeBehavioralAdapter {
            source: self.source.clone(),
        })
    }
}

#[test]
fn capture_records_examined_revisions_skips_unsettled_and_answers_exact_completion() -> TestResult {
    install_runtime_declarations(&TEST_RUNTIMES);
    let (dir, home) = test_home()?;
    instrukt_core::fsx::write(
        home.root().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n"),
    )?;
    let checkout = dir.path().join("repo");
    instrukt_core::fsx::create_dir_all(&checkout)?;
    let now = ts("2026-12-08T10:00:00Z")?;
    let clock: Clock = Arc::new(move || now);

    let settled_session = SessionRef::parse("t3:s1")?;
    let empty_session = SessionRef::parse("t3:s2")?;
    let unsettled_session = SessionRef::parse("t3:s3")?;

    let source = FakeSource {
        identity: "fake:src-1".into(),
        batches: vec![ActivityBatch {
            incarnation: SourceIncarnation::new("inc-1".into()),
            sessions: vec![
                SessionActivity {
                    session: settled_session.clone(),
                    checkout: checkout.clone(),
                    provider: Some("claudeAgent".into()),
                    model: Some("claude-sonnet-5-5".into()),
                    model_version: None,
                    execution_revision: ExecutionRevision::new("rev-s1-v1".into()),
                    settled: true,
                    acts: vec![RuntimeAct {
                        native_item_id: "item-1".into(),
                        kind: RuntimeActKind::CommandExecution,
                        target: Some("git status".into()),
                        status: RuntimeActStatus::Completed,
                        exit_code: Some(0),
                        occurred_at: now,
                    }],
                },
                SessionActivity {
                    session: empty_session.clone(),
                    checkout: checkout.clone(),
                    provider: None,
                    model: None,
                    model_version: None,
                    execution_revision: ExecutionRevision::new("rev-s2-v1".into()),
                    settled: true,
                    acts: Vec::new(),
                },
                SessionActivity {
                    session: unsettled_session.clone(),
                    checkout: checkout.clone(),
                    provider: None,
                    model: None,
                    model_version: None,
                    execution_revision: ExecutionRevision::new("rev-s3-v1".into()),
                    settled: false,
                    acts: Vec::new(),
                },
            ],
            next_position: ActivityPosition("1".into()),
            more: false,
        }],
    };

    let runtimes = RuntimeRegistry::new().with(Arc::new(FakeBehavioralFactory { source }));
    let env = Env::default();
    let owner = WorkBehavioralExtraction::new(home.clone(), env.clone(), clock, runtimes.clone());

    let targets = vec![CaptureTarget {
        checkout,
        scope: AttributionScope::Project(ProjectSlug::parse("demo")?),
    }];
    let summary = owner.capture(
        &home,
        &env,
        &runtimes,
        &targets,
        CaptureBudget {
            max_sessions: 10,
            deadline: Instant::now() + Duration::from_secs(10),
        },
    )?;
    assert_eq!(
        summary,
        CaptureSummary::Completed {
            sessions: 3,
            acts: 1
        }
    );

    // Cursor did NOT advance because s3 was unsettled.
    assert_eq!(
        ActivityStore::latest_capture_position(&home, "fake:src-1")?,
        None
    );

    // Exact revision for settled sessions (s1 + s2) completes as Retained.
    let mut members = BTreeMap::new();
    members.insert(
        settled_session.clone(),
        ExecutionRevision::new("rev-s1-v1".into()),
    );
    members.insert(
        empty_session.clone(),
        ExecutionRevision::new("rev-s2-v1".into()),
    );
    let req = ExecutionCoverage {
        home: home.root().to_path_buf(),
        source: "fake:src-1".into(),
        incarnation: SourceIncarnation::new("inc-1".into()),
        members,
    };
    assert_eq!(
        owner.completion(&req),
        BehavioralCompletion::Completed {
            coverage: req,
            reference: "activity:fake:src-1:inc-1".into(),
            facts: ExtractionFacts::Retained,
        }
    );

    // Empty-only session completes as ExaminedEmpty.
    let mut empty_only = BTreeMap::new();
    empty_only.insert(empty_session, ExecutionRevision::new("rev-s2-v1".into()));
    let empty_req = ExecutionCoverage {
        home: home.root().to_path_buf(),
        source: "fake:src-1".into(),
        incarnation: SourceIncarnation::new("inc-1".into()),
        members: empty_only,
    };
    assert_eq!(
        owner.completion(&empty_req),
        BehavioralCompletion::Completed {
            coverage: empty_req,
            reference: "activity:fake:src-1:inc-1".into(),
            facts: ExtractionFacts::ExaminedEmpty,
        }
    );

    // Stale revision stays Pending.
    let mut stale_members = BTreeMap::new();
    stale_members.insert(settled_session, ExecutionRevision::new("rev-s1-v2".into()));
    let stale_req = ExecutionCoverage {
        home: home.root().to_path_buf(),
        source: "fake:src-1".into(),
        incarnation: SourceIncarnation::new("inc-1".into()),
        members: stale_members,
    };
    assert_eq!(owner.completion(&stale_req), BehavioralCompletion::Pending);

    // Unsettled session stays Pending.
    let mut unsettled_members = BTreeMap::new();
    unsettled_members.insert(
        unsettled_session,
        ExecutionRevision::new("rev-s3-v1".into()),
    );
    let unsettled_req = ExecutionCoverage {
        home: home.root().to_path_buf(),
        source: "fake:src-1".into(),
        incarnation: SourceIncarnation::new("inc-1".into()),
        members: unsettled_members,
    };
    assert_eq!(
        owner.completion(&unsettled_req),
        BehavioralCompletion::Pending
    );
    Ok(())
}

#[test]
fn unconfigured_runtime_returns_unsupported_without_error() -> TestResult {
    let (dir, home) = test_home()?;
    instrukt_core::fsx::write(
        home.root().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
    )?;
    let env = Env::default();
    let now = ts("2026-12-08T10:00:00Z")?;
    let clock: Clock = Arc::new(move || now);
    let runtimes = RuntimeRegistry::default();
    let owner = WorkBehavioralExtraction::new(home.clone(), env.clone(), clock, runtimes.clone());
    let targets = vec![CaptureTarget {
        checkout: dir.path().to_path_buf(),
        scope: AttributionScope::Project(ProjectSlug::parse("demo")?),
    }];
    assert_eq!(
        owner.capture(
            &home,
            &env,
            &runtimes,
            &targets,
            CaptureBudget {
                max_sessions: 10,
                deadline: Instant::now() + Duration::from_secs(10),
            },
        )?,
        CaptureSummary::Unsupported
    );
    let req = ExecutionCoverage {
        home: home.root().to_path_buf(),
        source: "fake:src-1".into(),
        incarnation: SourceIncarnation::new("inc-1".into()),
        members: BTreeMap::new(),
    };
    assert_eq!(owner.completion(&req), BehavioralCompletion::Unsupported);
    Ok(())
}
