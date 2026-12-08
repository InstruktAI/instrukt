//! Integration tests for T3 read-only behavioral activity extraction through
//! the public `RuntimeAdapter::behavioral_activity_source` interface
//! (`project/instrukt/spec/feature/runtime/t3`, `project/instrukt/spec/feature/work/runtime-activity`).

use std::error::Error;
use std::path::{Path, PathBuf};

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{Connection, OpenFlags, params};
use instrukt_runtime::RuntimeAdapter as _;
use instrukt_runtime::behavioral::{RuntimeAct, RuntimeActKind, RuntimeActStatus};
use instrukt_runtime_t3::T3;

type TestResult = Result<(), Box<dyn Error>>;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Result<Self, Box<dyn Error>> {
        let unique = format!(
            "instrukt-t3-behavioral-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        );
        let path = std::env::temp_dir().join(unique);
        instrukt_core::fsx::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = instrukt_core::fsx::remove_dir_all(&self.0);
    }
}

fn seed_projection_db(path: &Path) -> Result<Connection, Box<dyn Error>> {
    let db = instrukt_core::fsx::open_database(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    db.execute_batch(
        "CREATE TABLE projection_projects(project_id TEXT PRIMARY KEY, workspace_root TEXT NOT NULL, deleted_at TEXT);
         CREATE TABLE orchestration_v2_projection_threads(thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, created_at TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_turn_items(turn_item_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, ordinal INTEGER NOT NULL, type TEXT NOT NULL, status TEXT NOT NULL, updated_at TEXT NOT NULL, payload_json TEXT NOT NULL);
         CREATE TABLE orchestration_v2_turn_item_positions(thread_id TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_messages(message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_runs(run_id TEXT, thread_id TEXT, status TEXT, payload_json TEXT, PRIMARY KEY(thread_id, run_id));
         CREATE TABLE orchestration_v2_projection_nodes(thread_id TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_subagents(subagent_id TEXT PRIMARY KEY, thread_id TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_context_handoffs(thread_id TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_runtime_requests(runtime_request_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_plans(thread_id TEXT, payload_json TEXT);
         CREATE TABLE mcp_app_model_context(thread_id TEXT, payload_json TEXT);
         CREATE TABLE projection_thread_messages(thread_id TEXT, payload_json TEXT);
         CREATE TABLE orchestration_events(sequence INTEGER PRIMARY KEY, application_event_version INTEGER, aggregate_kind TEXT, stream_id TEXT, event_type TEXT, payload_json TEXT, command_id TEXT);
         CREATE TABLE orchestration_v2_effect_outbox(effect_id TEXT PRIMARY KEY, thread_id TEXT, effect_type TEXT, status TEXT, payload_json TEXT);
         CREATE TABLE orchestration_v2_projection_context_transfers(context_transfer_id TEXT PRIMARY KEY, source_thread_id TEXT, target_thread_id TEXT, type TEXT, status TEXT, payload_json TEXT);",
    )?;
    Ok(db)
}

#[test]
fn reads_qualified_t3_turn_items_deleted_ancestors_worktrees_and_execution_revisions() -> TestResult
{
    let dir = TempDir::new("reads")?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let t3_home = dir.path().join("t3-home");
    let userdata = t3_home.join("userdata");
    instrukt_core::fsx::create_dir_all(&userdata)?;
    let env = Env::from_pairs([("T3CODE_HOME", t3_home.to_string_lossy().into_owned())]);

    let project_root = dir.path().join("project-a");
    instrukt_core::fsx::create_dir_all(project_root.join(".git/worktrees/wt-1"))?;
    let linked_wt = dir.path().join("wt-1");
    instrukt_core::fsx::create_dir_all(&linked_wt)?;
    instrukt_core::fsx::write(
        linked_wt.join(".git"),
        format!(
            "gitdir: {}\n",
            project_root.join(".git/worktrees/wt-1").display()
        ),
    )?;

    let db_path = userdata.join("statev2.sqlite");
    let db = seed_projection_db(&db_path)?;
    db.execute(
        "INSERT INTO projection_projects(project_id, workspace_root, deleted_at) VALUES ('p1', ?1, NULL)",
        [project_root.to_string_lossy().as_ref()],
    )?;
    db.execute(
        "INSERT INTO projection_projects(project_id, workspace_root, deleted_at) VALUES ('p-wt', ?1, NULL)",
        [linked_wt.to_string_lossy().as_ref()],
    )?;

    // 1. Thread with all five qualified snake_case turn-item kinds.
    let thread_payload = serde_json::json!({
        "id": "t-acts",
        "modelSelection": {"provider": "claudeAgent", "model": "claude-sonnet-5-5"}
    })
    .to_string();
    db.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-acts', 'p1', 'Acts', '2026-12-08T08:00:00Z', '2026-12-08T08:01:00Z', NULL, NULL, ?1)",
        [&thread_payload],
    )?;
    let items = [
        (
            "i1",
            1,
            "command_execution",
            "completed",
            serde_json::json!({
                "type": "command_execution",
                "input": "API_KEY=secret curl https://private.example/x",
                "output": "SECRET_STDOUT_LEAK",
                "exitCode": 0
            }),
        ),
        (
            "i2",
            2,
            "file_change",
            "completed",
            serde_json::json!({
                "type": "file_change",
                "fileName": "src/main.rs",
                "diffStr": "SECRET_DIFF_PAYLOAD"
            }),
        ),
        (
            "i3",
            3,
            "file_search",
            "completed",
            serde_json::json!({
                "type": "file_search",
                "pattern": "crates/**/*.rs",
                "results": [{"fileName": "SECRET_RESULT_PATH"}]
            }),
        ),
        (
            "i4",
            4,
            "web_search",
            "completed",
            serde_json::json!({
                "type": "web_search",
                "patterns": ["SECRET_SEARCH_QUERY"],
                "results": [{"url": "https://secret.example"}]
            }),
        ),
        (
            "i5",
            5,
            "dynamic_tool",
            "completed",
            serde_json::json!({
                "type": "dynamic_tool",
                "toolName": "erp.list_invoices",
                "input": {"token": "SECRET_TOOL_INPUT"},
                "output": {"data": "SECRET_TOOL_OUTPUT"}
            }),
        ),
    ];
    for (id, ord, kind, status, payload) in items {
        db.execute(
            "INSERT INTO orchestration_v2_projection_turn_items VALUES (?1, 't-acts', ?2, ?3, ?4, '2026-12-08T08:01:00Z', ?5)",
            params![id, ord, kind, status, payload.to_string()],
        )?;
    }

    // 2. Zero-item thread (settled=true, acts=[]).
    db.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-empty', 'p1', 'Empty', '2026-12-08T08:02:00Z', '2026-12-08T08:02:00Z', NULL, NULL, '{}')",
        [],
    )?;

    // 3. Deleted fork-source ancestor (deleted_at IS NOT NULL) must STILL be examined.
    db.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-deleted-ancestor', 'p1', 'Ancestor', '2026-12-08T08:03:00Z', '2026-12-08T08:03:00Z', NULL, '2026-12-08T08:03:30Z', '{}')",
        [],
    )?;

    // 4. Linked-worktree thread with an in-progress item (settled=false).
    db.execute(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t-wt-running', 'p-wt', 'WT', '2026-12-08T08:04:00Z', '2026-12-08T08:04:00Z', NULL, NULL, '{}')",
        [],
    )?;
    db.execute(
        "INSERT INTO orchestration_v2_projection_turn_items VALUES ('i-run', 't-wt-running', 1, 'command_execution', 'running', '2026-12-08T08:04:00Z', '{\"input\":\"cargo test\"}')",
        [],
    )?;
    drop(db);

    let adapter = T3::default();
    let source = adapter.behavioral_activity_source(&home, &env)?;
    assert!(!source.source_identity().is_empty());

    let batch = source.read_changes(std::slice::from_ref(&project_root), None, 10)?;
    assert!(!batch.more);
    assert_eq!(batch.sessions.len(), 4);

    let acts_session = &batch.sessions[0];
    assert_eq!(acts_session.session.to_string(), "t3:t-acts");
    assert!(acts_session.settled);
    assert_eq!(acts_session.provider.as_deref(), Some("claudeAgent"));
    assert_eq!(acts_session.model.as_deref(), Some("claude-sonnet-5-5"));
    let expected_ts: jiff::Timestamp = "2026-12-08T08:01:00Z".parse()?;
    assert_eq!(
        acts_session.acts,
        vec![
            RuntimeAct {
                native_item_id: "i1".into(),
                kind: RuntimeActKind::CommandExecution,
                target: Some("curl".into()),
                status: RuntimeActStatus::Completed,
                exit_code: Some(0),
                occurred_at: expected_ts,
            },
            RuntimeAct {
                native_item_id: "i2".into(),
                kind: RuntimeActKind::FileChange,
                target: Some("src/main.rs".into()),
                status: RuntimeActStatus::Completed,
                exit_code: None,
                occurred_at: expected_ts,
            },
            RuntimeAct {
                native_item_id: "i3".into(),
                kind: RuntimeActKind::FileSearch,
                target: Some("crates/**/*.rs".into()),
                status: RuntimeActStatus::Completed,
                exit_code: None,
                occurred_at: expected_ts,
            },
            RuntimeAct {
                native_item_id: "i4".into(),
                kind: RuntimeActKind::WebSearch,
                target: None,
                status: RuntimeActStatus::Completed,
                exit_code: None,
                occurred_at: expected_ts,
            },
            RuntimeAct {
                native_item_id: "i5".into(),
                kind: RuntimeActKind::ToolCall,
                target: Some("erp.list_invoices".into()),
                status: RuntimeActStatus::Completed,
                exit_code: None,
                occurred_at: expected_ts,
            },
        ]
    );

    let empty_session = &batch.sessions[1];
    assert_eq!(empty_session.session.to_string(), "t3:t-empty");
    assert!(empty_session.settled);
    assert!(empty_session.acts.is_empty());

    let deleted_session = &batch.sessions[2];
    assert_eq!(deleted_session.session.to_string(), "t3:t-deleted-ancestor");
    assert!(deleted_session.settled);
    assert!(!deleted_session.execution_revision.as_str().is_empty());

    let wt_session = &batch.sessions[3];
    assert_eq!(wt_session.session.to_string(), "t3:t-wt-running");
    assert!(!wt_session.settled);
    assert_eq!(wt_session.checkout, project_root);

    // Mutating the deleted ancestor's projection changes its execution revision.
    let db = instrukt_core::fsx::open_database(&db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute(
        "INSERT INTO orchestration_v2_projection_messages VALUES ('m1', 't-deleted-ancestor', 'user', '{\"id\":\"m1\"}')",
        [],
    )?;
    drop(db);
    let batch2 = source.read_changes(std::slice::from_ref(&project_root), None, 10)?;
    let deleted_after = batch2
        .sessions
        .iter()
        .find(|s| s.session.to_string() == "t3:t-deleted-ancestor")
        .ok_or("missing deleted ancestor in second batch")?;
    assert_ne!(
        deleted_after.execution_revision,
        deleted_session.execution_revision
    );
    Ok(())
}
