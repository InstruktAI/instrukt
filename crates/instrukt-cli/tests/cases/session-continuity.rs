//! Runtime-owned threads and native child records, exercised through instrukt's CLI.
#![allow(clippy::unwrap_used, reason = "isolated CLI setup")]
use crate::common;
use crate::fixtures::flavor;
use crate::fixtures::runtime;
use crate::fixtures::work as support;
use crate::fixtures::workflow;
use flavor::{Tracked, change};
use instrukt_core::config::TODO_OWNER_ROLE;
use instrukt_runner::keyed::todo_key;
use runtime::FakeT3;
/// The state database of `project`'s instrukt home, opened directly.
fn state_db(project: &Tracked) -> instrukt_core::state_db::rusqlite::Connection {
    instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap()
}
/// The role section of the help instrukt renders for the native thread
/// `native` in `cwd`; a caller without an assignment renders none.
fn role_help(project: &Tracked, cwd: &std::path::Path, native: &str) -> String {
    let output = project
        .env
        .instrukt(cwd)
        .env("T3CODE_THREAD_ID", native)
        .args(["--help"])
        .assert()
        .success();
    let help = support::redact(&project.env.normalized_stdout(&output));
    help.split_once("\nRole:")
        .map_or(help.clone(), |(_, role)| format!("Role:{role}"))
}
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS3
#[test]
fn runner_pickup_attaches_one_claim_and_role_attempt_to_the_managed_worktree() {
    let p = Tracked::new(true);
    change(&p, "parser");
    p.todo([
        "artifacts",
        "write",
        "parser",
        "implementation-plan",
        "Implement the parser change.",
    ]);
    p.todo([
        "artifacts",
        "write",
        "parser",
        "plan-review-findings",
        "Approved.",
    ]);
    p.todo([
        "stamp",
        "parser",
        "--verdict",
        "approve",
        "--phase",
        "plan_review",
    ]);
    p.tick();
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    let fake = FakeT3::create(&p.env);
    let worktree = fake.worktree("s1");
    assert!(worktree.is_dir());
    insta::assert_snapshot!(p.env.git(&worktree, ["branch", "--show-current"]), @"parser/work");
    insta::assert_snapshot!(
        "readable-orchestrator-title",
        support::redact(&fake.title("s1"))
    );
    let branch = p.env.git(&worktree, ["branch", "--show-current"]);
    let branch_ref = format!("branch refs/heads/{branch}");
    let registered = p.repo.git(["worktree", "list", "--porcelain"]);
    assert_eq!(
        registered
            .lines()
            .filter(|line| *line == branch_ref)
            .count(),
        1
    );
    let native = format!("t3:{}", fake.native_id("s1"));
    let db = state_db(&p);
    let claims: u64 = db
        .query_row(
            "SELECT COUNT(*) FROM todos WHERE slug='parser' AND claim_machine IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(claims, 1);
    let (claim, session, attached, attempt_branch, accepted, runtime_tree, runtime_branch): (
        String,
        String,
        String,
        String,
        bool,
        String,
        String,
    ) = db
        .query_row(
            "SELECT t.claim_session,b.session,b.worktree,b.branch,r.accepted,r.worktree,r.branch
         FROM todos t JOIN session_bindings b ON b.todo_id=t.id
         JOIN runtime_bindings r ON r.semantic_key=b.semantic_key
         WHERE t.slug='parser' AND b.released_at IS NULL AND b.role='todo-owner'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(claim, native);
    assert_eq!(session, native);
    assert_eq!(attempt_branch, branch);
    assert_eq!(runtime_branch, branch);
    assert_eq!(std::path::Path::new(&attached), worktree);
    assert_eq!(std::path::Path::new(&runtime_tree), worktree);
    assert!(accepted);
    let attempts: u64 = db.query_row(
        "SELECT COUNT(*) FROM session_bindings b JOIN todos t ON b.todo_id=t.id WHERE t.slug='parser' AND b.released_at IS NULL",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(attempts, 1);
}
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS13
#[test]
fn lost_start_result_recovers_the_same_orchestrator_and_its_phase_worktree() {
    let p = Tracked::new(true);
    change(&p, "parser");
    p.rt.kill_runner_on_next_start();
    p.env.run(p.env.home(), ["tick"]).failure();
    // T3 already runs the orchestrator: its first turn reads its reserved
    // assignment while work has yet to record its session.
    let fake = FakeT3::create(&p.env);
    let native = fake.native_id("s1");
    let key = fake.key("s1");
    let command = fake.command_id("s1");
    let worktree = fake.worktree("s1");
    let branch = p.env.git(&worktree, ["branch", "--show-current"]);
    let db = state_db(&p);
    let accepted: bool = db
        .query_row(
            "SELECT accepted FROM runtime_bindings WHERE semantic_key=?1",
            [&key],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!accepted);
    // A migrated unresolved launch keeps its original options, identity and
    // storage-only evidence through same-generation reconciliation.
    db.execute_batch("DROP TABLE IF EXISTS outside_pull_requests;
        CREATE TABLE withdrawal_intents (todo_id TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE, branch TEXT, branch_head TEXT, worktrees TEXT NOT NULL, workspace_path TEXT NOT NULL, workspace TEXT NOT NULL, branch_state TEXT NOT NULL DEFAULT 'pending', started_at TEXT NOT NULL);
        CREATE TABLE connector_states (company TEXT NOT NULL, connector TEXT NOT NULL, state TEXT NOT NULL, failure TEXT, updated_at TEXT NOT NULL, PRIMARY KEY (company, connector));
        ALTER TABLE connected_conversations ADD COLUMN needs_explicit_rollover INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE mcp_sign_ins ADD COLUMN link TEXT;
        ALTER TABLE mcp_sign_ins ADD COLUMN link_sent_at TEXT;
        ALTER TABLE mcp_sign_ins ADD COLUMN told_at TEXT;
        ALTER TABLE runtime_bindings DROP COLUMN last_start_attempt_at;
        CREATE TABLE poll_deferrals (project TEXT NOT NULL PRIMARY KEY, until TEXT NOT NULL, cause TEXT);
        CREATE TABLE runtime_key_locks (runtime TEXT NOT NULL, semantic_key TEXT NOT NULL, project TEXT, owner TEXT NOT NULL, acquired_at TEXT NOT NULL, PRIMARY KEY (runtime, semantic_key));
        DROP TABLE agent_availability;
        CREATE TABLE agent_availability (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
        CREATE TABLE agent_quota (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
        ALTER TABLE todos RENAME COLUMN retired_agent TO agent;
        ALTER TABLE todos RENAME COLUMN retired_tier TO tier;
        UPDATE runtime_bindings SET request=json_set(request,'$.preferences',json('[{\"agent\":\"claude\"}]'));
        ALTER TABLE conversation_turns DROP COLUMN reply_reference;
        ALTER TABLE reflections DROP COLUMN native_issue;
        ALTER TABLE runtime_generations ADD COLUMN legacy_evidence TEXT;
        DROP TABLE IF EXISTS github_surface_cursors;
        CREATE TABLE github_mention_cursors (todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE, scope_key TEXT NOT NULL, target_number INTEGER NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (todo_id, scope_key));
        CREATE TABLE review_input_cursors (project TEXT NOT NULL, pull_request INTEGER NOT NULL, scope_key TEXT NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (project, pull_request, scope_key));
        PRAGMA user_version=56;").unwrap();
    drop(db);
    p.env.upgrade().success();
    std::fs::write(p.env.instrukt_home().join("agents.yaml"),"schema_version: 5\nroles: {todo-owner: {candidates: [{profile: codex, model: gpt-6.1-sol}]}}").unwrap();
    let db = state_db(&p);
    let call = |cwd: &std::path::Path, args: &[&str]| {
        p.env
            .instrukt(cwd)
            .env("T3CODE_THREAD_ID", &native)
            .args(args)
            .assert()
    };
    let first_turn = role_help(&p, p.repo.path(), &native);
    call(p.repo.path(), &["todo", "show", "parser"]).success();
    call(p.repo.path(), &["docs", "index"]).success();
    p.tick();
    p.tick();
    let preserved:bool=db.query_row("SELECT json_extract(request,'$.retired_preferences[0].agent')='claude' AND json_type(request,'$.preferences') IS NULL AND json_extract(request,'$.selection.model')=?2 FROM runtime_bindings WHERE semantic_key=?1", instrukt_core::state_db::rusqlite::params![key,fake.model("s1")],|row|row.get(0)).unwrap();
    assert!(preserved);
    assert_eq!(p.rt.started_count(), 1);
    assert_eq!(fake.threads(), vec![native.clone()]);
    assert_eq!(fake.key("s1"), key);
    assert_eq!(fake.command_id("s1"), command);
    assert_eq!(fake.worktree("s1"), worktree);
    assert!(worktree.is_dir());
    assert_eq!(p.env.git(&worktree, ["branch", "--show-current"]), branch);
    let recovered: (String, String, String, String, bool) = db
        .query_row(
            "SELECT session,start_key,worktree,branch,accepted FROM runtime_bindings WHERE semantic_key=?1",
            [&key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        recovered,
        (
            format!("t3:{native}"),
            command,
            worktree.to_str().unwrap().to_owned(),
            branch,
            true
        )
    );
    let bound: (String, String, String) = db
        .query_row(
            "SELECT t.claim_session,b.session,b.worktree FROM todos t JOIN session_bindings b ON b.todo_id=t.id WHERE b.semantic_key=?1 AND b.released_at IS NULL",
            [&key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        bound,
        (
            format!("t3:{native}"),
            format!("t3:{native}"),
            worktree.to_str().unwrap().to_owned()
        )
    );
    assert_eq!(fake.message_count("s1"), 1);
    assert_eq!(role_help(&p, p.repo.path(), &native), first_turn);
    insta::assert_snapshot!("lost-start-orchestrator-role", first_turn);
    // Rewound to the window after the runtime accepted the start and recorded
    // its worktree, a focused orchestrator works in that worktree.
    let file = p.env.instrukt_home().join("agents.yaml");
    let mut agents: serde_yaml_ng::Value = serde_yaml_ng::from_str(
        &std::fs::read_to_string(&file)
            .unwrap_or_else(|_| instrukt_core::config::SHIPPED_AGENTS.to_owned()),
    )
    .unwrap();
    agents["roles"]["todo-owner"]["class"] = "focused".into();
    std::fs::write(&file, serde_yaml_ng::to_string(&agents).unwrap()).unwrap();
    let recorded: String = db
        .query_row(
            "SELECT worktree FROM runtime_bindings WHERE semantic_key=?1 AND accepted",
            [&key],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(std::path::Path::new(&recorded), worktree);
    db.execute("UPDATE session_bindings SET session=NULL,worktree=NULL,evidence=json_set(evidence,'$.session',json('null'),'$.worktree',json('null')) WHERE semantic_key=?1",[&key]).unwrap();
    db.execute(
        "UPDATE todos SET claim_session=NULL WHERE slug='parser'",
        [],
    )
    .unwrap();
    call(&worktree, &["docs", "render"]).success();
    // An attempt another session holds is not this start's assignment.
    db.execute("UPDATE session_bindings SET session='t3:unrelated',evidence=json_set(evidence,'$.session','t3:unrelated') WHERE semantic_key=?1",[&key]).unwrap();
    let refused = call(&worktree, &["todo", "show", "parser"]).failure();
    insta::assert_snapshot!(
        "unrelated-binding-start-refused",
        support::redact(&p.env.normalized_stderr(&refused))
    );
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS24
#[test]
fn a_deleted_preparer_leaves_its_task_visibly_stalled() {
    let mut p = Tracked::new(true);
    let preparer = p.authorized_task("weekly-status", "2030-01-06T09:00:00Z", &[]);
    p.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(p.rt.started_count(), 1);
    assert_eq!(p.rt.sent_count(&preparer), 1);

    let fake = FakeT3::create(&p.env);
    let native = fake.native_id(&preparer);
    fake.delete(&preparer);

    p.tick_at("2030-01-06T09:01:20Z");
    p.tick_at("2030-01-06T09:02:20Z");
    assert!(
        fake.threads().is_empty(),
        "no replacement conversation may receive a deleted preparer's task run: {:?}",
        fake.threads()
    );
    let status_out = p
        .env
        .run(p.repo.path(), ["events", "status", "--json"])
        .success();
    let status: serde_json::Value =
        serde_json::from_slice(&status_out.get_output().stdout).unwrap();
    let stopped = status["stopped_executions"].as_array().unwrap();
    assert_eq!(stopped.len(), 1, "{status}");
    assert_eq!(stopped[0]["todo"], "weekly-status");
    assert_eq!(stopped[0]["session"], format!("t3:{native}"));
    let db = state_db(&p);
    let mut stmt = db
        .prepare("SELECT payload FROM events WHERE name='runner.attention.execution_stalled'")
        .unwrap();
    let stalled_events: usize = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|row| serde_json::from_str::<serde_json::Value>(&row.unwrap()).unwrap())
        .filter(|payload| payload["todo"] == "weekly-status" && payload["cause"] == "gone")
        .count();
    assert_eq!(
        stalled_events, 1,
        "deleted preparer must raise stalled attention once without replacement"
    );
}

/// `execution_stalled` events raised for `todo` with `cause`.
fn stalled_events(project: &Tracked, todo: &str, cause: &str) -> usize {
    let db = state_db(project);
    let mut stmt = db
        .prepare("SELECT payload FROM events WHERE name='runner.attention.execution_stalled'")
        .unwrap();
    stmt.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|row| serde_json::from_str::<serde_json::Value>(&row.unwrap()).unwrap())
        .filter(|payload| payload["todo"] == todo && payload["cause"] == cause)
        .count()
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS31
#[test]
fn a_preparer_waiting_on_a_live_delegate_is_neither_recovered_nor_reported() {
    let mut p = Tracked::new(true);
    let preparer = p.authorized_task("weekly-status", "2030-01-06T09:00:00Z", &[]);
    p.tick_at("2030-01-06T09:00:20Z");
    let fake = FakeT3::create(&p.env);
    let briefed = fake.message_count(&preparer);
    // Its turn is complete; T3's live shell reports `waiting` with the delegate's background task.
    fake.park_on_delegate(&preparer, "design peer");

    p.tick_at("2030-01-06T09:01:20Z");
    p.tick_at("2030-01-06T09:02:20Z");
    p.tick_at("2030-01-06T09:03:20Z");
    assert_eq!(fake.message_count(&preparer), briefed);
    assert_eq!(stalled_events(&p, "weekly-status", "stopped"), 0);

    // Even if shell status is `completed`, `blockedOnThreadWait: true` keeps the runner waiting.
    fake.set_status(&preparer, "completed");
    fake.change(&preparer, "pendingBackgroundTasks", serde_json::json!([]));
    fake.change(&preparer, "blockedOnThreadWait", serde_json::json!(true));
    p.tick_at("2030-01-06T09:04:20Z");
    assert_eq!(fake.message_count(&preparer), briefed);
    assert_eq!(stalled_events(&p, "weekly-status", "stopped"), 0);

    // Once the wait clears, the finished turn is recovered normally, and if the
    // recovery turn also ends without evidence it is reported stalled once.
    fake.change(&preparer, "blockedOnThreadWait", serde_json::json!(false));
    p.tick_at("2030-01-06T09:05:20Z");
    assert_eq!(fake.message_count(&preparer), briefed + 1);
    fake.set_status(&preparer, "completed");
    p.tick_at("2030-01-06T09:06:20Z");
    assert_eq!(stalled_events(&p, "weekly-status", "stopped"), 1);
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS1
#[test]
fn an_unset_runtime_is_the_compiled_one() {
    let p = Tracked::new(false);
    std::fs::write(
        p.env.instrukt_home().join("instrukt.yaml"),
        "schema_version: 18\n",
    )
    .unwrap();
    p.env
        .run(p.repo.path(), ["sessions", "list", "--json"])
        .success();
    assert!(!p.rt.calls().is_empty());
}
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS19
#[test]
fn operational_listing_filters_only_known_settled_activity_and_keeps_unknown_times() {
    let p = Tracked::new(false);
    let fake = FakeT3::create(&p.env);
    for id in ["active", "recent", "old", "unknown"] {
        fake.seed(
            id,
            p.repo.path(),
            &format!("instrukt:run:{id}"),
            "Native assignment",
        );
    }
    for id in ["recent", "old", "unknown"] {
        fake.set_status(id, "completed");
        fake.change(id, "settled", true.into());
    }
    fake.change("old", "updatedAt", "2020-01-01T00:00:00Z".into());
    fake.change("unknown", "updatedAt", serde_json::Value::Null);
    let list = p
        .env
        .instrukt(p.repo.path())
        .env("INSTRUKT_NOW", "2026-11-07T10:00:00Z")
        .args(["sessions", "list", "--json"])
        .assert()
        .success();
    let items: Vec<serde_json::Value> = serde_json::from_slice(&list.get_output().stdout).unwrap();
    assert_eq!(items.len(), 3);
    insta::assert_snapshot!(
        "recent-active-and-settled-sessions",
        support::redact(&p.env.normalized_stdout(&list))
    );
    let all = p
        .env
        .run(p.repo.path(), ["sessions", "list", "--all", "--json"])
        .success();
    assert_eq!(
        serde_json::from_slice::<Vec<serde_json::Value>>(&all.get_output().stdout)
            .unwrap()
            .len(),
        4
    );
    p.env
        .run(
            p.repo.path(),
            ["sessions", "list", "--all", "--since", "3d"],
        )
        .failure();
    p.env
        .run(p.repo.path(), ["sessions", "list", "--since", "bad"])
        .failure();
}
fn pending_builder() -> (workflow::Crew, serde_json::Value) {
    let crew = workflow::Crew::new();
    crew.project.create("parser", "change", "Improve parser.");
    crew.write("parser", "implementation-plan", "Improve depth.");
    crew.write("parser", "plan-review-findings", "Approved.");
    crew.stamp(
        "parser",
        &["--verdict", "approve", "--phase", "plan_review"],
    );
    crew.next("work", "parser");
    let child = crew.worker("parser", "setup", None);
    (crew, child)
}
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS14
#[test]
fn an_idle_parents_native_child_result_has_no_instrukt_ending_delivery() {
    let (crew, child) = pending_builder();
    crew.runtime.open_session("lead-1");
    crew.runtime.finish(
        child["session"]
            .as_str()
            .unwrap()
            .strip_prefix("t3:")
            .unwrap(),
        "completed",
        "Native completion result.",
    );
    crew.project.env.run(crew.root(), ["tick"]).success();
    assert_eq!(FakeT3::create(&crew.project.env).message_count("lead-1"), 0);
    let result = crew.todo(["show", "parser"]);
    insta::assert_snapshot!(
        "native-ending-record",
        support::redact(
            &result.replace(
                crew.project
                    .env
                    .path("")
                    .to_str()
                    .unwrap()
                    .trim_end_matches('/'),
                "[TMP]"
            )
        )
    );
}
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS15
#[test]
fn a_busy_parents_native_result_uses_no_instrukt_waiting_slot() {
    let (crew, child) = pending_builder();
    crew.runtime.open_session("lead-1");
    crew.runtime.set_status("lead-1", "running");
    crew.runtime.finish(
        child["session"]
            .as_str()
            .unwrap()
            .strip_prefix("t3:")
            .unwrap(),
        "completed",
        "Native result while parent runs.",
    );
    crew.project.env.run(crew.root(), ["tick"]).success();
    assert_eq!(FakeT3::create(&crew.project.env).message_count("lead-1"), 0);
    let active = crew
        .project
        .env
        .instrukt(crew.root())
        .args([
            "todo", "attempt", "parser", "--role", "setup", "--brief", "-",
        ])
        .write_stdin("Changed inputs are refused.")
        .assert();
    active.failure();
}
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS16
#[test]
fn native_failure_or_input_wait_never_becomes_instrukt_completion() {
    for state in ["failed", "needs-input"] {
        let (crew, child) = pending_builder();
        crew.runtime.open_session("lead-1");
        crew.runtime.set_status(
            child["session"]
                .as_str()
                .unwrap()
                .strip_prefix("t3:")
                .unwrap(),
            state,
        );
        crew.project.env.run(crew.root(), ["tick"]).success();
        assert_eq!(FakeT3::create(&crew.project.env).message_count("lead-1"), 0);
        crew.project
            .env
            .instrukt(crew.root())
            .args([
                "todo", "attempt", "parser", "--role", "setup", "--brief", "-",
            ])
            .write_stdin("Changed inputs stay blocked.")
            .assert()
            .failure();
    }
}
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS17
#[test]
fn a_later_todo_reusing_a_slug_dispatches_under_its_own_identity() {
    let p = Tracked::new(true);
    let create = || {
        p.todo([
            "create",
            "parser",
            "Scheduled parser check.",
            "--kind",
            "task",
            "--schedule",
            "cron:0 9 * * *",
            "--approved",
        ]);
    };
    let identity = |slug: &str| -> String {
        state_db(&p)
            .query_row("SELECT id FROM todos WHERE slug=?1", [slug], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let binding = |id: &str| -> (String, String) {
        state_db(&p)
            .query_row(
                "SELECT b.semantic_key,b.session FROM session_bindings b
                 JOIN todos t ON t.id=b.todo_id
                 WHERE b.todo_id=?1 AND b.released_at IS NULL AND b.session=t.claim_session",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    create();
    p.tick();
    let fake = FakeT3::create(&p.env);
    let earlier_id = identity("parser");
    let earlier_key = fake.key("s1");
    let earlier_session = fake.native_id("s1");
    let earlier_title = fake.title("s1");
    p.todo(["update", "parser", "--slug", "earlier-parser"]);

    create();
    let later_id = identity("parser");
    assert_ne!(later_id, earlier_id);
    p.tick();
    assert_eq!(fake.threads().len(), 2);
    let later_session = fake.native_id("s2");
    assert_ne!(later_session, earlier_session);
    assert_eq!(fake.title("s2"), earlier_title);
    let later_key = fake.key("s2");
    assert_eq!(later_key, todo_key("demo", &later_id, TODO_OWNER_ROLE, 1));
    assert_eq!(
        earlier_key,
        todo_key("demo", &earlier_id, TODO_OWNER_ROLE, 1)
    );
    assert_ne!(later_key, earlier_key);
    let later_binding = (later_key.clone(), format!("t3:{later_session}"));
    assert_eq!(binding(&later_id), later_binding);
    assert_eq!(
        binding(&earlier_id),
        (earlier_key.clone(), format!("t3:{earlier_session}"))
    );
    assert_eq!(fake.message_count("s1"), 1);

    p.todo(["update", "parser", "--slug", "later-parser"]);
    p.tick();
    assert_eq!(identity("later-parser"), later_id);
    assert_eq!(fake.threads().len(), 2);
    assert_eq!(fake.native_id("s2"), later_session);
    assert_eq!(fake.key("s2"), later_key);
    assert_eq!(binding(&later_id), later_binding);
    assert_eq!(fake.key("s1"), earlier_key);
}
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS18
#[test]
fn approval_wakes_a_settled_orchestrator_in_its_retained_conversation() {
    let p = Tracked::new(true);
    change(&p, "parser");
    p.tick();
    let fake = FakeT3::create(&p.env);
    let native = fake.native_id("s1");
    let key = fake.key("s1");
    let initial_run = fake.active_run("s1");
    fake.set_status("s1", "completed");
    fake.change("s1", "settled", true.into());
    p.todo(["artifacts", "write", "parser", "prd", "Keep parser depth."]);
    p.todo([
        "artifacts",
        "write",
        "parser",
        "prd-review-findings",
        "Approve current requirements.",
    ]);
    p.todo([
        "stamp",
        "parser",
        "--verdict",
        "approve",
        "--phase",
        "prd_review",
    ]);
    assert!(fake.settled("s1"));
    p.todo(["stamp", "parser", "--prd-approved", "--by", "human"]);
    assert_eq!(fake.threads().len(), 1);
    assert_eq!(fake.message_count("s1"), 2);
    assert_eq!(fake.native_id("s1"), native);
    assert_eq!(fake.key("s1"), key);
    assert!(!fake.settled("s1"));
    assert_ne!(fake.active_run("s1"), initial_run);
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS5
// spec: project/instrukt/spec/feature/workflow/workflow-definition UC-WD2
#[test]
fn unattended_requirements_admit_workspace_capabilities_and_refuse_missing_operations() {
    let crew = workflow::Crew::new();
    let path = "docs/domain/crew/workflow/workflow.yaml";
    let supported = crew.flavor.repo.read(path).replace(
        "requires: []",
        "requires: [worktree_create, shared_delegation, worktree_attach]",
    );
    crew.flavor.repo.write(path, &supported);
    crew.flavor.republish(
        &crew.project.env,
        "declare supported workspace capabilities",
    );
    let revision = crew
        .project
        .env
        .run(crew.root(), ["config", "get", "--revision"])
        .success();
    let revision = String::from_utf8_lossy(&revision.get_output().stdout);
    crew.project
        .env
        .run(
            crew.root(),
            [
                "config",
                "patch",
                "--revision",
                revision.trim(),
                "--yaml",
                "modules: {todos: true}",
            ],
        )
        .success();
    let content = crew.flavor.repo.read(path).replace(
        "requires: [worktree_create, shared_delegation, worktree_attach]",
        "requires: [notify]",
    );
    crew.flavor.repo.write(path, &content);
    crew.flavor
        .republish(&crew.project.env, "declare required native linking");
    let before = std::fs::read(crew.root().join("instrukt.yaml")).unwrap();
    let revision = crew
        .project
        .env
        .run(crew.root(), ["config", "get", "--revision"])
        .success();
    let revision = String::from_utf8_lossy(&revision.get_output().stdout);
    let _refused = crew
        .project
        .env
        .run(
            crew.root(),
            [
                "config",
                "patch",
                "--revision",
                revision.trim(),
                "--yaml",
                "modules: {todos: true}",
            ],
        )
        .failure();
    let cause = String::from_utf8_lossy(&_refused.get_output().stderr);
    insta::assert_snapshot!(support::redact(&crew.project.env.normalized_text(&cause)), @"instrukt: refused; nothing was written: [TMP]/demo/instrukt.yaml: modules.todos: [TMP]/home/.instrukt/docs/crew/workflow/workflow.yaml requires notify; runtime `t3` lacks this capability");
    assert_eq!(
        std::fs::read(crew.root().join("instrukt.yaml")).unwrap(),
        before
    );
    assert_eq!(crew.runtime.calls().len(), 0);
}

#[test]
fn disappearing_optional_native_project_metadata_still_recovers_the_same_reserved_thread() {
    let p = Tracked::new(true);
    change(&p, "parser");
    let fake = FakeT3::create(&p.env);
    fake.flag("silent-start", true);
    p.tick();
    fake.flag("silent-start", false);
    p.tick();
    fake.flag("hide-project-id", true);
    p.tick();
    assert_eq!(fake.threads().len(), 1);
    assert_eq!(fake.message_count("s1"), 1);
    insta::assert_snapshot!(
        "recovered-without-native-project-id",
        support::redact(&p.todo(["show", "parser"]))
    );
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS27
#[test]
fn a_released_orchestrator_stays_settled_after_another_session_takes_its_todo_up() {
    let p = Tracked::new(true);
    change(&p, "parser");
    p.tick();
    let fake = FakeT3::create(&p.env);
    let first = fake.native_id("s1");
    let worktree = fake.worktree("s1");
    p.env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &first)
        .args(["todo", "update", "parser", "--unclaim"])
        .assert()
        .success();
    fake.set_status("s1", "completed");
    fake.change("s1", "settled", true.into());
    let released = fake.message_count("s1");
    // Another session takes the todo up in its workspace before the
    // runner looks again.
    let start = p
        .env
        .command(std::path::Path::new("t3"), p.repo.path())
        .args([
            "thread",
            "start",
            "--title",
            "todo-owner · parser",
            "--",
            p.repo.path().to_str().unwrap(),
            "Developer picks the parser up.",
        ])
        .output()
        .unwrap();
    assert!(start.status.success());
    let second = String::from_utf8(start.stdout).unwrap().trim().to_owned();
    // Its native record places it in the retained todo worktree, as T3
    // records a thread started in an existing worktree.
    let branch = p.env.git(&worktree, ["branch", "--show-current"]);
    fake.change(&second, "worktreePath", worktree.to_str().unwrap().into());
    fake.change(&second, "branch", branch.into());
    let proof = runtime::placement_evidence(
        &p.env,
        &runtime::NativePlacement {
            cwd: &worktree,
            slug: "parser",
            role: "todo-owner",
            session: &second,
        },
    );
    p.env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &second)
        .args(["todo", "work", "parser", "--placement-evidence", "-"])
        .write_stdin(proof)
        .assert()
        .success();
    p.tick();
    p.tick();
    // Any turn the runner started on the first thread ends again without
    // recording evidence.
    fake.set_status("s1", "completed");
    p.tick();
    let status = p
        .env
        .run(p.repo.path(), ["events", "status", "--json"])
        .success();
    let report: serde_json::Value = serde_json::from_slice(&status.get_output().stdout).unwrap();
    // Inputs received after the release, the settled marker, and the
    // stopped executions listed, checked together.
    assert_eq!(
        (
            fake.message_count("s1") - released,
            fake.settled("s1"),
            report["stopped_executions"].clone(),
        ),
        (0, true, serde_json::json!([])),
        "{}",
        fake.messages("s1")
    );
}

#[test]
fn deliberate_entry_requires_native_recorded_placement_and_never_adopts_incidental_cwd() {
    let crew = workflow::Crew::new();
    let slug = "deliberate-placement";
    crew.project
        .create(slug, "change", "Bind the recorded native workspace.");
    crew.write(
        slug,
        "implementation-plan",
        "Use the same verified phase workspace.",
    );
    crew.write(slug, "plan-review-findings", "Approved.");
    crew.stamp(slug, &["--verdict", "approve", "--phase", "plan_review"]);
    let runtime_calls = crew.runtime.calls().len();
    let path = crew.workspace(slug);
    let before = crew.todo(["show", slug]);
    let denied = crew
        .project
        .env
        .instrukt(&path)
        .args(["todo", "work", slug])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "deliberate-native-placement-required",
        String::from_utf8_lossy(&denied.get_output().stderr)
    );
    assert_eq!(before, crew.todo(["show", slug]));
    let proof = runtime::placement_evidence(
        &crew.project.env,
        &runtime::NativePlacement {
            cwd: &path,
            slug,
            role: "todo-lead",
            session: "lead-1",
        },
    );
    let mut wrong: serde_json::Value = serde_json::from_str(&proof).unwrap();
    wrong["worktree"] = crew.root().to_string_lossy().into_owned().into();
    crew.project
        .env
        .instrukt(&path)
        .args(["todo", "work", slug, "--placement-evidence", "-"])
        .write_stdin(wrong.to_string())
        .assert()
        .failure();
    assert_eq!(before, crew.todo(["show", slug]));
    crew.project
        .env
        .instrukt(&path)
        .args(["todo", "work", slug, "--placement-evidence", "-"])
        .write_stdin(proof)
        .assert()
        .success();
    assert_eq!(crew.runtime.calls().len(), runtime_calls);
}

#[test]
fn renaming_during_a_lost_start_preserves_the_original_key_branch_and_opening_input() {
    let p = Tracked::new(true);
    change(&p, "parser");
    let fake = FakeT3::create(&p.env);
    fake.flag("silent-start", true);
    p.tick();
    let key = fake.title("s1");
    let opening = fake.message("s1", 0);
    p.todo(["update", "parser", "--slug", "parser-depth"]);
    p.tick();
    assert_eq!(fake.threads().len(), 1);
    assert_eq!(fake.title("s1"), key);
    assert_eq!(fake.message("s1", 0), opening);
    assert_eq!(fake.message_count("s1"), 1);
    insta::assert_snapshot!(
        "renamed-start-recovered",
        support::redact(&p.todo(["show", "parser-depth"]))
    );
}

#[test]
fn deliberate_phase_placement_fetches_remote_main_while_local_main_lags() {
    let p = Tracked::without_nats(false);
    change(&p, "fresh-base");
    let old = p.repo.head();
    let other = p
        .env
        .clone_repo(&p.env.path("demo-origin.git"), "integrator");
    other.write("integrated.txt", "reviewed green delivery");
    let delivered = other.commit("integrator: promote verified candidate");
    other.git(["push", "--quiet", "origin", "main"]);
    assert_eq!(p.repo.git(["rev-parse", "origin/main"]), old);
    let out = p
        .env
        .run(p.repo.path(), ["todo", "work", "fresh-base"])
        .success();
    let value: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(value["placement"]["from"], "origin/main");
    assert_eq!(value["placement"]["base"], delivered);
    assert_eq!(p.repo.head(), old);
    assert_eq!(p.rt.started_count(), 0);
}

#[test]
fn a_failed_phase_fetch_never_uses_the_stale_local_base() {
    let p = Tracked::without_nats(false);
    change(&p, "no-fetch");
    p.repo.git([
        "remote",
        "set-url",
        "origin",
        p.env.path("missing-origin.git").to_str().unwrap(),
    ]);
    p.env
        .run(p.repo.path(), ["todo", "work", "no-fetch"])
        .failure();
    assert_eq!(p.rt.started_count(), 0);
    let branches = p.repo.git([
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads/no-fetch/work",
    ]);
    assert_eq!(branches.lines().count(), 0);
}

#[test]
fn releasing_a_driver_resumes_its_same_native_phase_and_tree_on_pickup() {
    let p = Tracked::new(true);
    change(&p, "resume-parser");
    p.tick();
    let fake = FakeT3::create(&p.env);
    let worktree = fake.worktree("s1");
    p.env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", fake.native_id("s1"))
        .args(["todo", "update", "resume-parser", "--unclaim"])
        .assert()
        .success();
    p.tick();
    assert_eq!(fake.threads().len(), 1);
    assert!(worktree.is_dir());
    assert_eq!(fake.message_count("s1"), 2);
    insta::assert_snapshot!(
        "retained-driver-resumed",
        support::redact(&p.todo(["show", "resume-parser"]))
    );
}

#[test]
fn renamed_target_retrieval_reads_the_retained_preparation_assignment() {
    let p = Tracked::new(true);
    change(&p, "old-parser");
    p.tick();
    let fake = FakeT3::create(&p.env);
    let worktree = fake.worktree("s1");
    let file = worktree.join("docs/project/spec/feature/parser.md");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file,"---\ndescription: The retained parser contract.\ndelivered_by: [old-parser]\n---\n# Parser — Spec\n\n## What it is\n\nThe parser.\n\n## Canonical fields\n\nKeep this contract in its retained tree.\n").unwrap();
    p.env
        .run(p.repo.path(), ["docs", "index", "--target", "old-parser"])
        .success();
    p.env
        .run(
            p.repo.path(),
            [
                "docs",
                "get",
                "project/demo/spec/feature/parser",
                "--target",
                "old-parser",
            ],
        )
        .success();
    p.todo(["update", "old-parser", "--slug", "new-parser"]);
    let file = worktree.join("docs/project/spec/feature/parser.md");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("\n<!-- planned:new-parser -->\nA refinement authored under the intermediate name.\n<!-- /planned:new-parser -->\n");
    std::fs::write(file, text).unwrap();
    p.todo(["update", "new-parser", "--slug", "final-parser"]);
    let index = p
        .env
        .run(p.repo.path(), ["docs", "index", "--target", "final-parser"])
        .success();
    let read = p
        .env
        .run(
            p.repo.path(),
            [
                "docs",
                "get",
                "project/demo/spec/feature/parser",
                "--target",
                "final-parser",
            ],
        )
        .success();
    insta::assert_snapshot!(
        "renamed-target-retained-source",
        support::redact(
            &p.env.normalized_bytes(
                &[
                    index.get_output().stdout.clone(),
                    read.get_output().stdout.clone()
                ]
                .concat()
            )
        )
    );
}

/// Enters preparation and reserves the todo's planner through the CLI,
/// returning the selection exposed to native delegation.
fn planner_attempt_output(crew: &workflow::Crew, slug: &str) -> serde_json::Value {
    crew.next("prepare", slug);
    let tree = crew.phase_workspace(slug, true);
    let result = crew
        .project
        .env
        .instrukt(&tree)
        .args([
            "todo",
            "attempt",
            slug,
            "--role",
            "planner",
            "--procedure",
            "crew/procedure/plan",
            "--args",
            slug,
            "--brief",
            "-",
        ])
        .write_stdin("Use the resolved native model inputs.")
        .assert()
        .success();
    let reply: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    reply["selection"].clone()
}

#[test]
fn native_dispatch_facts_carry_the_resolved_family_model_effort_and_options() {
    let crew = workflow::Crew::new();
    let slug = "native-selection";
    common::agent_profiles(
        &crew.project.env,
        "default: {candidates: [{profile: claude, model: claude-opus-5-5, effort: high, fastMode: false}]}\n",
    );
    crew.project
        .create(slug, "change", "Carry resolved native inputs.");
    insta::assert_json_snapshot!(
        "native-selection-facts",
        planner_attempt_output(&crew, slug)
    );
}

#[test]
fn proven_native_no_start_retries_with_the_next_available_model() {
    let crew = workflow::Crew::new();
    let slug = "native-fallback";
    common::agent_profiles(
        &crew.project.env,
        "default: {candidates: [{profile: codex, model: gpt-6-astra, effort: high}, {profile: codex, model: gpt-6.1-sol, effort: high}]}\n",
    );
    crew.project
        .create(slug, "change", "Retry only after proof of no native start.");
    crew.next("prepare", slug);
    let tree = crew.phase_workspace(slug, true);
    let attempt = || {
        crew.project
            .env
            .instrukt(&tree)
            .args([
                "todo",
                "attempt",
                slug,
                "--role",
                "planner",
                "--procedure",
                "crew/procedure/plan",
                "--args",
                slug,
                "--brief",
                "-",
            ])
            .write_stdin("Retain this original brief.")
            .assert()
            .success()
    };
    let first = attempt();
    let first: serde_json::Value = serde_json::from_slice(&first.get_output().stdout).unwrap();
    // This is explicit no-start evidence, never a timeout or empty listing.
    crew.project
        .env
        .instrukt(&tree)
        .args([
            "todo",
            "attempt",
            slug,
            "--role",
            "planner",
            "--attempt",
            "1",
            "--not-started",
            "--reason",
            "Native rejection confirmed before child creation.",
        ])
        .assert()
        .success();
    crew.project
        .env
        .run(
            &tree,
            [
                "agents",
                "status",
                "codex",
                "unavailable",
                "--model",
                "gpt-6-astra",
                "--until",
                "2099-01-01T00:00:00Z",
                "--reason",
                "quota",
            ],
        )
        .success();
    let retry = attempt();
    let second: serde_json::Value = serde_json::from_slice(&retry.get_output().stdout).unwrap();
    assert_eq!(first["attempt"].as_u64(), second["attempt"].as_u64());
    insta::assert_snapshot!(
        "native-model-chain-fallback",
        support::redact(
            &String::from_utf8_lossy(&retry.get_output().stdout).replace(
                crew.project
                    .env
                    .path("")
                    .to_str()
                    .unwrap()
                    .trim_end_matches('/'),
                "[TMP]"
            )
        )
    );
}

#[test]
fn a_kickback_round_trip_resumes_the_retained_work_driver_without_resetting_its_tree() {
    let p = Tracked::new(true);
    let slug = "round-trip";
    change(&p, slug);
    p.todo([
        "artifacts",
        "write",
        slug,
        "implementation-plan",
        "The initial plan.",
    ]);
    p.todo([
        "artifacts",
        "write",
        slug,
        "plan-review-findings",
        "Approved initial plan.",
    ]);
    p.todo([
        "stamp",
        slug,
        "--verdict",
        "approve",
        "--phase",
        "plan_review",
    ]);
    p.tick();
    let fake = FakeT3::create(&p.env);
    let retained = fake.worktree("s1");
    std::fs::write(
        retained.join("retained.txt"),
        "Committed work from before kickback.",
    )
    .unwrap();
    p.env.git(&retained, ["add", "retained.txt"]);
    p.env.git(
        &retained,
        ["commit", "--quiet", "-m", "retain partial implementation"],
    );
    let head = p.env.git(&retained, ["rev-parse", "HEAD"]);
    p.github
        .set_branch(flavor::REPOSITORY, "round-trip/work", &head)
        .unwrap();
    p.env
        .instrukt(&retained)
        .env("T3CODE_THREAD_ID", fake.native_id("s1"))
        .args([
            "todo",
            "stamp",
            slug,
            "--kickback",
            "--reason",
            "Revise the plan while preserving implementation.",
        ])
        .assert()
        .success();
    p.env
        .instrukt(&retained)
        .env("T3CODE_THREAD_ID", fake.native_id("s1"))
        .args(["todo", "update", slug, "--unclaim"])
        .assert()
        .success();
    // Single unified todo-owner resumes the retained driver s1 in place without spawning a second prepare thread.
    p.tick();
    assert_eq!(fake.threads().len(), 1, "{}", p.todo(["show", slug]));
    assert_eq!(fake.message_count("s1"), 2);
    assert!(retained.join("retained.txt").is_file());
    assert_eq!(p.env.git(&retained, ["rev-parse", "HEAD"]), head);
    insta::assert_snapshot!(
        "kickback-retained-driver",
        support::redact(&p.todo(["show", slug]))
    );
}

#[test]
fn legacy_key_only_thread_is_reused_after_a_lost_start() {
    let p = Tracked::new(true);
    change(&p, "legacy-parser");
    let fake = FakeT3::create(&p.env);
    fake.flag("silent-start", true);
    p.tick();
    let key = fake.key("s1");
    fake.change("s1", "title", key.clone().into());
    fake.flag("silent-start", false);
    p.tick();
    assert_eq!(fake.threads().len(), 1);
    assert_eq!(fake.title("s1"), key);
    assert_eq!(fake.message_count("s1"), 1);
    let out = p
        .env
        .run(p.repo.path(), ["sessions", "list", "--all", "--json"])
        .success();
    let sessions: Vec<serde_json::Value> =
        serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(sessions[0]["semantic_key"], key);
    assert_eq!(sessions[0]["title"], key);
}

fn deliberate_preparation() -> (Tracked, FakeT3, String, std::path::PathBuf, String) {
    let p = Tracked::new(true);
    change(&p, "native-parser");
    let plan = p
        .env
        .run(p.repo.path(), ["todo", "work", "native-parser"])
        .success();
    let value: serde_json::Value = serde_json::from_slice(&plan.get_output().stdout).unwrap();
    let placement = &value["placement"];
    let start = p
        .env
        .command(std::path::Path::new("t3"), p.repo.path())
        .args([
            "thread",
            "start",
            "--title",
            &format!(
                "todo-owner · native-parser · {}",
                placement["key"].as_str().unwrap()
            ),
            "--worktree",
            placement["from"].as_str().unwrap(),
            "--branch",
            placement["branch"].as_str().unwrap(),
            "--",
            p.repo.path().to_str().unwrap(),
            "Native orchestrator opening.",
        ])
        .output()
        .unwrap();
    assert!(start.status.success());
    let id = String::from_utf8(start.stdout).unwrap().trim().to_owned();
    let fake = FakeT3::create(&p.env);
    let tree = fake.worktree(&id);
    let proof = runtime::placement_evidence(
        &p.env,
        &runtime::NativePlacement {
            cwd: &tree,
            slug: "native-parser",
            role: "todo-owner",
            session: &id,
        },
    );
    p.env
        .instrukt(&tree)
        .env("T3CODE_THREAD_ID", &id)
        .args(["todo", "work", "native-parser", "--placement-evidence", "-"])
        .write_stdin(proof)
        .assert()
        .success();
    let title = fake.title(&id);
    (p, fake, id, tree, title)
}
#[test]
fn renamed_deliberate_driver_resumes_with_its_captured_title() {
    let (p, fake, id, tree, title) = deliberate_preparation();
    p.env
        .instrukt(&tree)
        .env("T3CODE_THREAD_ID", &id)
        .args([
            "todo",
            "update",
            "native-parser",
            "--slug",
            "native-parser-renamed",
            "--unclaim",
        ])
        .assert()
        .success();
    p.tick();
    assert_eq!(fake.threads().len(), 1);
    assert_eq!(fake.message_count(&id), 2);
    assert_eq!(fake.title(&id), title);
}
#[test]
fn deliberately_bound_driver_keeps_its_native_identity_after_a_relabel() {
    let (p, fake, id, tree, title) = deliberate_preparation();
    let key = title.rsplit(" · ").next().unwrap();
    fake.change(&id, "title", format!("Changed label · {key}").into());
    p.env
        .instrukt(&tree)
        .env("T3CODE_THREAD_ID", &id)
        .args(["todo", "update", "native-parser", "--unclaim"])
        .assert()
        .success();
    p.tick();
    assert_eq!(
        fake.threads().len(),
        1,
        "{}",
        String::from_utf8_lossy(
            &p.env
                .run(p.env.home(), ["events", "status", "--json"])
                .get_output()
                .stdout
        )
    );
    assert_eq!(fake.message_count(&id), 2);

    // This legacy native admission has no retained opening request. It is
    // not recreated from a guessed brief; the phase worktree stays intact.
    fake.delete(&id);
    p.tick();
    assert!(fake.threads().is_empty());
    assert!(tree.is_dir());
}

// spec: project/instrukt/spec/feature/runtime/t3 UC-SS28
#[test]
fn a_pickup_whose_launch_answers_before_its_worktree_is_prepared_is_accepted_in_that_worktree() {
    let p = Tracked::new(true);
    change(&p, "parser");
    let fake = FakeT3::create(&p.env);
    fake.prepare_worktree();
    std::thread::scope(|scope| {
        let pickup = scope.spawn(|| p.tick());
        common::wait_until(
            "the pickup reads its launched thread while T3 still prepares the worktree",
            std::time::Duration::from_secs(45),
            || fake.read_while_preparing("s1"),
        );
        fake.finish_preparation("s1");
        pickup.join().unwrap();
    });
    assert_eq!(p.rt.started_count(), 1);
    let native = format!("t3:{}", fake.native_id("s1"));
    let shown: serde_json::Value = serde_json::from_slice(
        &p.env
            .run(p.repo.path(), ["todo", "show", "parser", "--json"])
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    let orchestrator = shown["ledger"]["active_attempts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|attempt| attempt["role"] == "todo-owner")
        .unwrap();
    assert_eq!(orchestrator["session"], native.as_str());
    let workspace = &shown["ledger"]["workspace"];
    let worktree = fake.worktree("s1");
    assert_eq!(
        std::path::Path::new(workspace["worktree_path"].as_str().unwrap()),
        worktree
    );
    assert_eq!(workspace["worktree_exists"], true);
    insta::assert_snapshot!(p.env.git(&worktree, ["branch", "--show-current"]), @"parser/work");
    let start = format!("runtime-start:t3:{}", fake.key("s1"));
    let events: serde_json::Value = serde_json::from_slice(
        &p.env
            .run(p.env.home(), ["events", "status", "--json"])
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert!(
        events["workers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|worker| worker["worker"] != start.as_str())
    );
    assert_eq!(fake.message_count("s1"), 1);
}

/// The failures `instrukt events status` reports for conversation `D30`,
/// with the test's folder and the opaque diagnostic reference masked.
fn reported_failures(c: &crate::fixtures::conversing::Company) -> Vec<String> {
    let folder = c.env.path("");
    let folder = folder.to_str().unwrap().trim_end_matches('/');
    c.conversations()
        .conversations
        .into_iter()
        .filter(|row| row.conversation == "D30")
        .flat_map(|row| row.failures)
        .map(|failure| {
            let failure = failure.replace(folder, "[TMP]");
            match failure.split_once("[diagnostic:") {
                Some((cause, _)) => format!("{cause}[diagnostic]"),
                None => failure,
            }
        })
        .collect()
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS29
#[test]
fn sessions_start_and_receive_input_only_in_their_checkouts_own_runtime_project() {
    use crate::fixtures::conversing::{Company, wait};
    // History is off, so the conversation relay is the only source reader.
    let mut c = Company::on(common::TestEnv::new(), ", history: false", "", "");
    let home = instrukt_core::home::Home::at_user_home(c.env.home().into());
    let checkout = home.company_dir(&c.company());
    // The company's home has no runtime project of its own; the operator's
    // home folder, which contains it, is one.
    c.env.withdraw_runtime_project(&checkout);
    c.runtime.add_project(c.env.home());
    let ancestor = c.runtime.project_at(c.env.home()).unwrap();
    c.run();
    c.slack.direct("D30", "USTEVEN", "Is the report ready?");
    // Starting the session registers the exact checkout and starts there.
    let session = c.session();
    let own = c.runtime.project_at(&checkout).unwrap();
    assert_ne!(own, ancestor);
    assert_eq!(c.runtime.project_id(&session), own);
    c.finish_turn(&session, 0, "The report is ready.");
    wait("the answer", || c.answer_bodies().len() == 1);
    insta::assert_snapshot!(c.answer_bodies().last().unwrap(), @"The report is ready.");
    // The bound thread belongs to the ancestor project, as bindings recorded
    // under it do, and is idle: new work reaches a successor in the
    // checkout's own project and none of it the old thread.
    c.runtime.place_thread(&session, c.env.home());
    instrukt_core::state_db::rusqlite::Connection::open(
        c.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap()
    .execute(
        "UPDATE runtime_bindings SET project_id=?1 WHERE session=?2",
        [
            ancestor.as_str(),
            &format!("t3:{}", c.runtime.native_id(&session)),
        ],
    )
    .unwrap();
    let delivered = c.runtime.message_count(&session);
    let before = c.sessions();
    c.slack.direct("D30", "USTEVEN", "Who signs it off?");
    let successor = c.wait_for_new_session(&before);
    assert_eq!(c.runtime.project_id(&successor), own);
    c.finish_turn(&successor, 0, "");
    wait("the work reaches the successor", || {
        c.runtime.message_count(&successor) == 2
    });
    assert_eq!(c.runtime.message_count(&session), delivered);
    c.finish_turn(&successor, 1, "Ada signs it off.");
    wait("the second answer", || {
        c.answer_bodies().len() == 2 && c.conversations().conversations.is_empty()
    });
    insta::assert_snapshot!(c.answer_bodies().last().unwrap(), @"Ada signs it off.");
    // A running bound thread in the ancestor project keeps the work pending
    // and receives none of it; the runner reports the thread and the
    // checkout, and that it rolls over once idle.
    c.runtime.place_thread(&successor, c.env.home());
    c.runtime.set_status(&successor, "running");
    let received = c.runtime.message_count(&successor);
    c.slack.direct("D30", "USTEVEN", "And the date?");
    wait("the reported cause", || !reported_failures(&c).is_empty());
    let thread = c.runtime.native_id(&successor);
    insta::assert_json_snapshot!(
        reported_failures(&c)
            .into_iter()
            .map(|failure| failure.replace(&thread, "[THREAD]"))
            .collect::<Vec<_>>(),
        @r#"
[
  "t3 conversation delivery: thread t3:[THREAD] runs in a runtime project not rooted at [TMP]/home/.instrukt/companies/acme; it rolls over once idle or archived [diagnostic]"
]
"#
    );
    assert_eq!(c.runtime.message_count(&successor), received);
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS30
#[test]
fn an_unaccepted_pickup_idle_in_another_runtime_project_rolls_over_to_the_checkouts_own() {
    let p = Tracked::new(true);
    change(&p, "parser");
    let fake = FakeT3::create(&p.env);
    // T3 creates the orchestrator, and the runner dies before it accepts
    // the start: the pickup stays recorded and unaccepted.
    fake.flag("die-after-start", true);
    p.env.run(p.env.home(), ["tick"]);
    let key = fake.key("s1");
    let own = fake.project_at(p.repo.path()).unwrap();
    // The thread belongs to a project rooted at a folder containing the
    // checkout, holds a folder of that project that is no worktree of the
    // checkout, and is idle; the retained request names that project.
    let ancestor = p.repo.path().parent().unwrap().to_path_buf();
    fake.add_project(&ancestor);
    let foreign = fake.project_at(&ancestor).unwrap();
    let created = fake.worktree("s1");
    p.env.git(
        p.repo.path(),
        ["worktree", "remove", "--force", created.to_str().unwrap()],
    );
    p.env.git(p.repo.path(), ["branch", "-D", "parser/work"]);
    let misplaced = p.env.path("foreign-worktrees/parser");
    std::fs::create_dir_all(&misplaced).unwrap();
    fake.place_thread("s1", &ancestor);
    fake.change("s1", "worktreePath", misplaced.to_str().unwrap().into());
    fake.set_status("s1", "completed");
    state_db(&p)
        .execute(
            "UPDATE runtime_bindings SET project_id=?1,request=json_set(request,'$.native_launch.project_id',?1) WHERE semantic_key=?2",
            [foreign.as_str(), key.as_str()],
        )
        .unwrap();
    p.tick();
    // A successor starts in the checkout's own project, on a registered
    // worktree of the todo's branch, and is the orchestrator the todo binds.
    let threads = fake.threads();
    assert_eq!(threads.len(), 2, "{threads:?}");
    let successor = threads
        .iter()
        .find(|id| **id != fake.native_id("s1"))
        .unwrap()
        .clone();
    assert_eq!(fake.project_id(&successor), own);
    assert_eq!(fake.key(&successor), key);
    let worktree = fake.worktree(&successor);
    insta::assert_snapshot!(p.env.git(&worktree, ["branch", "--show-current"]), @"parser/work");
    assert!(
        p.env
            .git(p.repo.path(), ["worktree", "list", "--porcelain"])
            .lines()
            .any(|line| line == format!("worktree {}", worktree.display()))
    );
    let shown: serde_json::Value = serde_json::from_slice(
        &p.env
            .run(p.repo.path(), ["todo", "show", "parser", "--json"])
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    let orchestrator = shown["ledger"]["active_attempts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|attempt| attempt["role"] == "todo-owner")
        .unwrap();
    assert_eq!(orchestrator["session"], format!("t3:{successor}"));
    // The misplaced thread is left as it is and receives nothing more, and
    // no failed start is reported for the pickup.
    assert_eq!(fake.project_id("s1"), foreign);
    assert_eq!(fake.message_count("s1"), 1);
    assert_eq!(fake.message_count(&successor), 1);
    let events: serde_json::Value = serde_json::from_slice(
        &p.env
            .run(p.env.home(), ["events", "status", "--json"])
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    let start = format!("runtime-start:t3:{key}");
    let failures: Vec<_> = events["workers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|worker| worker["worker"] == start.as_str())
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS20
#[test]
fn an_older_settled_standing_agent_is_discovered_without_the_listing_window() {
    use super::procedure_event_delivery::Responsibility;
    let mut r = Responsibility::delivery_only();
    r.computer
        .env
        .set_env("INSTRUKT_NOW", "2030-01-08T00:00:00Z");
    r.append("initial");
    r.tick();
    let original = r.delivered_to("initial");
    r.runtime
        .change("s1", "title", "Renamed standing agent".into());
    r.runtime.set_status("s1", "completed");
    r.runtime.change("s1", "settled", true.into());
    r.runtime
        .change("s1", "settledAt", "2030-01-04T00:00:00Z".into());
    r.runtime
        .change("s1", "updatedAt", "2030-01-04T00:00:00Z".into());
    let listed = r
        .computer
        .env
        .run(r.computer.project.path(), ["sessions", "list", "--json"])
        .success();
    let rows: serde_json::Value = serde_json::from_slice(&listed.get_output().stdout).unwrap();
    assert!(rows.as_array().unwrap().is_empty());
    r.append("next");
    r.tick();
    assert_eq!(r.runtime.threads().len(), 1);
    assert_eq!(r.runtime.message_count("s1"), 2);
    assert_eq!(r.delivered_to("next"), original);
    assert!(!r.runtime.settled("s1"));
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS10
#[test]
fn a_failed_delivery_remains_pending_for_the_same_standing_conversation() {
    let r = super::procedure_event_delivery::Responsibility::delivery_only();
    r.append("initial");
    r.tick();
    let original = r.delivered_to("initial");
    r.runtime.consume("s1");

    r.runtime.flag("send-failure", true);
    r.append("next");
    r.tick();
    assert_eq!(r.runtime.threads(), [r.runtime.native_id("s1")]);
    assert_eq!(r.runtime.message_count("s1"), 1);
    assert_eq!(r.delivered_to("next"), original);
    let (delivery, input): (String, String) = r.computer.db().query_row(
        "SELECT d.state, i.state FROM standing_deliveries d JOIN runtime_inputs i ON i.input_id=d.input_id AND (i.runtime || ':' || i.session)=d.target WHERE d.event_id='next'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(delivery, "pending_input");
    assert_eq!(input, "selected");

    r.runtime.flag("send-failure", false);
    r.tick();
    assert_eq!(r.runtime.threads(), [r.runtime.native_id("s1")]);
    assert_eq!(r.delivered_to("next"), original);
    assert_eq!(r.runtime.message_count("s1"), 2);
    let retry = r.runtime.message("s1", 1);
    let entries: Vec<_> = retry
        .lines()
        .filter(|line| line.starts_with("Entry:"))
        .collect();
    insta::assert_snapshot!(entries.join("\n"), @"Entry: event:next:reactions/procedure/respond:project:fork");
}
