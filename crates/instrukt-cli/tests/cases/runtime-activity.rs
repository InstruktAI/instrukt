//! `project/instrukt/spec/feature/work/runtime-activity`: background capture of
//! compact runtime acts into `state/activity.db`, exact-revision completion for
//! thread retention, stale-revision deferral, and deleted fork-source ancestor
//! coverage.

use crate::common::{TestEnv, t3_readiness};
use crate::fixtures::documented;
use crate::fixtures::t3::FakeT3;
use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::home::Home;
use instrukt_todos::activity::{ActivityStore, RuntimeActKind};

const NOW: &str = "2026-12-01T00:00:00Z";
// 31 days after LONG_AGO: past the configured 30d window and before 90d.
const AFTER_30D_WINDOW: &str = "2026-06-01T00:00:00Z";
const LONG_AGO: &str = "2026-05-01T00:00:00Z";
const LONG_AGO_PLUS_1M: &str = "2026-05-01T00:01:00Z";

fn setup_retaining_env() -> std::io::Result<(TestEnv, std::path::PathBuf, FakeT3)> {
    let env = TestEnv::new();
    let repo = env.git_repo("demo");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\n"
        ),
    );
    repo.commit("init demo");
    let root = repo.path().to_path_buf();

    std::fs::create_dir_all(env.instrukt_home())?;
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n  notify: 'off'\n  purge_finished_after: 30d\nmodules:\n  history: true\n"
        ),
    )?;

    documented::sync(&env, &repo);
    let t3 = FakeT3::create(&env);
    t3.migrate_projection();
    t3_readiness::update(&env, |snapshot| {
        snapshot["environment"] = serde_json::json!({
            "environmentId": "runtime-activity-fixture",
            "serverVersion": include_str!("../../../instrukt-runtime-t3/t3.version").trim(),
            "orchestrationProtocolVersion": 2,
            "platform": {"os": "darwin", "arch": "arm64"},
        });
    });
    Ok((env, root, t3))
}

// spec: project/instrukt/spec/feature/work/runtime-activity UC-RA1
#[test]
fn runtime_activity_survives_retention_purge_without_payload_leak() {
    let (mut env, root, t3) = setup_retaining_env().unwrap();
    let thread = t3.developer_starts_in(&root);
    t3.human_dialogue_at(
        &thread,
        "PRIVATE_DIALOGUE_PROMPT_TEXT",
        "PRIVATE_DIALOGUE_REPLY_TEXT",
        LONG_AGO,
    );
    t3.add_turn_item(
        &thread,
        "item-cmd",
        1,
        "completed",
        LONG_AGO,
        serde_json::json!({
            "type": "command_execution",
            "input": "TOKEN=supersecret git status --short https://cred@private.example/repo",
            "output": "SECRET_STDOUT_OUTPUT_TEXT",
            "exitCode": 0
        }),
    );
    t3.add_turn_item(
        &thread,
        "item-file",
        2,
        "completed",
        LONG_AGO,
        serde_json::json!({
            "type": "file_change",
            "fileName": "crates/demo/src/lib.rs",
            "diffStr": "SECRET_DIFF_CONTENT"
        }),
    );
    t3.add_turn_item(
        &thread,
        "item-web",
        3,
        "completed",
        LONG_AGO,
        serde_json::json!({
            "type": "web_search",
            "patterns": ["SECRET_WEB_QUERY_PATTERN"],
            "results": [{"url": "https://secret.example/doc"}]
        }),
    );

    env.set_env("INSTRUKT_NOW", AFTER_30D_WINDOW);
    // History capture alone must not allow deletion before behavioral activity capture.
    env.run(&root, ["history", "extract", "--json"]).success();
    env.run(&root, ["tick", "--retention-maintenance"])
        .success();
    assert!(
        t3.listed(&root).contains(&thread),
        "thread must remain before runtime-activity capture runs"
    );

    // Run background runtime-activity capture.
    env.run(&root, ["tick", "--activity-capture"]).success();

    // Capture must not persist worker failure files under state/runner-workers/.
    let workers_dir = env.instrukt_home().join("state/runner-workers");
    assert!(
        !workers_dir.join("activity-capture").exists()
            && !workers_dir.join("activity-capture.json").exists(),
        "activity-capture must not write persisted worker state files"
    );

    // Now retention can purge the thread safely.
    env.run(&root, ["tick", "--retention-maintenance"])
        .success();
    assert!(
        !t3.listed(&root).contains(&thread),
        "thread must be purged once both history and behavioral activity capture complete"
    );

    // Compact runtime acts survive in state/activity.db after deletion.
    let home = Home::at_user_home(env.home().to_path_buf());
    let snap = ActivityStore::read_all(&home).unwrap();
    let expected_session = format!("t3:{thread}");
    let acts: Vec<_> = snap
        .runtime_acts
        .iter()
        .filter(|act| act.session_id == expected_session)
        .collect();
    assert_eq!(
        acts.len(),
        3,
        "all three compact acts must survive deletion"
    );
    assert!(acts.iter().any(|a| {
        a.kind == RuntimeActKind::CommandExecution
            && a.target.as_deref() == Some("git status")
            && a.exit_code == Some(0)
    }));
    assert!(acts.iter().any(|a| {
        a.kind == RuntimeActKind::FileChange
            && a.target.as_deref() == Some("crates/demo/src/lib.rs")
    }));
    assert!(
        acts.iter()
            .any(|a| a.kind == RuntimeActKind::WebSearch && a.target.is_none())
    );

    // Examine the deleted session's compact runtime activity through `instrukt eval query bypasses --json`.
    let queried = env
        .run(&root, ["eval", "query", "bypasses", "--json"])
        .success();
    let json: serde_json::Value = serde_json::from_slice(&queried.get_output().stdout).unwrap();
    assert_eq!(json["data"]["runtime_activity_available"], true);
    let sessions = json["data"]["sessions"].as_array().unwrap();
    let found = sessions
        .iter()
        .find(|s| s["session"] == expected_session)
        .expect("deleted thread's session must appear in `eval query bypasses`");
    // Exact structured JSON equality proves both exact compact acts and zero
    // payload/secret/dialogue leakage in the CLI output.
    assert_eq!(
        *found,
        serde_json::json!({
            "session": expected_session,
            "scope": { "kind": "project", "slug": "demo" },
            "role": null,
            "model": { "kind": "unknown" },
            "eval_fingerprint": null,
            "no_governed_actions": true,
            "preceding_by_kind": {
                "command_execution": [],
                "file_change": [],
                "web_search": []
            },
            "acts": [
                {
                    "kind": "command_execution",
                    "target": "git status",
                    "status": "completed",
                    "exit_code": 0,
                    "occurred_at": LONG_AGO
                },
                {
                    "kind": "file_change",
                    "target": "crates/demo/src/lib.rs",
                    "status": "completed",
                    "exit_code": null,
                    "occurred_at": LONG_AGO
                },
                {
                    "kind": "web_search",
                    "target": null,
                    "status": "completed",
                    "exit_code": null,
                    "occurred_at": LONG_AGO
                }
            ]
        })
    );

    // Raw SQLite file bytes on disk also hold zero secrets, outputs, diffs, or dialogue.
    let raw_bytes = std::fs::read(home.activity_db_file()).unwrap();
    for forbidden in [
        "PRIVATE_DIALOGUE_PROMPT_TEXT",
        "PRIVATE_DIALOGUE_REPLY_TEXT",
        "SECRET_STDOUT_OUTPUT_TEXT",
        "SECRET_DIFF_CONTENT",
        "SECRET_WEB_QUERY_PATTERN",
        "secret.example",
        "supersecret",
        "private.example",
    ] {
        let needle = forbidden.as_bytes();
        assert!(
            !raw_bytes.windows(needle.len()).any(|w| w == needle),
            "forbidden bytes `{forbidden}` leaked into state/activity.db"
        );
    }
}

#[test]
fn stale_revision_defers_purge_and_deleted_fork_ancestor_unblocks_purge() {
    let (mut env, root, t3) = setup_retaining_env().unwrap();
    env.set_env("INSTRUKT_NOW", NOW);

    // Part A: stale revision after capture defers purge until re-captured.
    let stale_thread = t3.developer_starts_in(&root);
    t3.human_dialogue_at(&stale_thread, "Initial prompt.", "Initial reply.", LONG_AGO);
    t3.add_turn_item(
        &stale_thread,
        "stale-item-1",
        1,
        "completed",
        LONG_AGO,
        serde_json::json!({"type": "command_execution", "input": "cargo check", "exitCode": 0}),
    );
    env.run(&root, ["history", "extract", "--json"]).success();
    env.run(&root, ["tick", "--activity-capture"]).success();

    // Mutate execution state of `stale_thread` after capture (still quiet beyond window),
    // and re-extract history so only behavioral extraction is stale (`ExtractionPending`).
    t3.add_turn_item(
        &stale_thread,
        "stale-item-2",
        2,
        "completed",
        LONG_AGO_PLUS_1M,
        serde_json::json!({"type": "command_execution", "input": "cargo test", "exitCode": 0}),
    );
    env.run(&root, ["history", "extract", "--json"]).success();
    env.run(&root, ["tick", "--retention-maintenance"])
        .success();
    let log_before = std::fs::read_to_string(env.log_dir().join("tick.log")).unwrap_or_default();
    assert!(
        t3.listed(&root).contains(&stale_thread),
        "stale-revision thread must stay Pending until re-captured"
    );
    let redacted_log: String = log_before
        .lines()
        .map(|line| {
            line.split_once(' ')
                .map_or(line, |(_, rest)| rest)
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!("stale-revision-deferral-tick-log", redacted_log);

    // With both switches, capture updates the stale revision and leaves
    // deletion to the next retention pass.
    env.run(
        &root,
        ["tick", "--retention-maintenance", "--activity-capture"],
    )
    .success();
    assert!(t3.listed(&root).contains(&stale_thread));
    env.run(&root, ["tick", "--retention-maintenance"])
        .success();
    assert!(
        !t3.listed(&root).contains(&stale_thread),
        "re-captured thread must be purged; tick.log:\n{}",
        std::fs::read_to_string(env.log_dir().join("tick.log")).unwrap_or_default()
    );
}

#[test]
fn deleted_fork_ancestor_is_captured_and_unblocks_fork_purge() {
    let (mut env, root, t3) = setup_retaining_env().unwrap();
    env.set_env("INSTRUKT_NOW", NOW);

    // Deleted fork-source ancestor (ReleasedContent member in LossSet)
    // is examined by capture despite deleted_at IS NOT NULL and unblocks fork deletion.
    let ancestor = t3.developer_starts_in(&root);
    t3.human_dialogue_at(&ancestor, "Ancestor prompt.", "Ancestor reply.", LONG_AGO);
    t3.add_turn_item(
        &ancestor,
        "anc-item-1",
        1,
        "completed",
        LONG_AGO,
        serde_json::json!({"type": "dynamic_tool", "toolName": "docs.search"}),
    );
    let fork = t3.developer_starts_in(&root);
    t3.human_dialogue_at(&fork, "Fork prompt.", "Fork reply.", LONG_AGO);
    t3.fork_from(&fork, &ancestor, false);
    t3.mark_thread_deleted(&ancestor, LONG_AGO);

    env.run(&root, ["history", "extract", "--json"]).success();
    env.run(&root, ["tick", "--activity-capture"]).success();
    env.run(&root, ["tick", "--retention-maintenance"])
        .success();
    assert!(
        !t3.listed(&root).contains(&fork),
        "fork with deleted ancestor must be purged once capture examines the deleted ancestor; tick.log:\n{}",
        std::fs::read_to_string(env.log_dir().join("tick.log")).unwrap_or_default()
    );

    let home = Home::at_user_home(env.home().to_path_buf());
    let snap = ActivityStore::read_all(&home).unwrap();
    let ancestor_session = format!("t3:{ancestor}");
    assert!(
        snap.runtime_acts
            .iter()
            .any(|a| a.session_id == ancestor_session
                && a.kind == RuntimeActKind::ToolCall
                && a.target.as_deref() == Some("docs.search")),
        "deleted fork-source ancestor's compact acts must be captured and retained"
    );
}
