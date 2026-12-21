//! Integration tests for governed-activity recording, write-free preservation,
//! store-fault invariance, pointer-only hygiene, and focused admission-refusal
//! recording (`project/instrukt/spec/feature/work/governed-activity`).

use std::time::Duration;

use instrukt_core::fsx::LockGuard;
use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::Connection;
use instrukt_todos::activity::ActivityStore;

use crate::common::TestEnv;
use crate::fixtures::documented;

#[test]
fn write_free_commands_and_wrapped_version_refusals_do_not_create_activity_store() {
    let env = TestEnv::new();
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/domain/ideas/concept/idea.md",
            documented::snippet("concept", "Idea", "An idea.", "", &[], "A fact."),
        )],
    );
    documented::sync(&env, &repo);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: demo\nmodules: {{todos: true}}\ngithub: {{repository: fixture/demo}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    // Remove activity files created during `sync` above so we measure write-free
    // commands from a clean state.
    let state = env.instrukt_home().join("state");
    for name in [
        "activity.db",
        "activity.db-wal",
        "activity.db-shm",
        "activity.lock",
    ] {
        let p = state.join(name);
        if p.exists() {
            std::fs::remove_file(p).unwrap();
        }
    }

    // Write-free / excluded commands must never create state/activity.db or state/activity.lock.
    env.run(repo.path(), ["--help"]).success();
    env.run(repo.path(), ["status"]).success();
    let _ = env.run(repo.path(), ["config", "validate", "--global"]);
    env.run(repo.path(), ["docs", "validate"]).success();
    env.run(repo.path(), ["docs", "schema", "docs/domain/ideas/concept"])
        .success();
    env.run(repo.path(), ["docs", "units"]).success();
    env.run(repo.path(), ["docs", "budget"]).success();
    env.run(env.home(), ["company", "list"]).success();
    env.run(env.home(), ["history", "search", "nothing"])
        .success();

    assert!(
        !state.join("activity.db").exists(),
        "write-free commands must not create state/activity.db"
    );
    assert!(
        !state.join("activity.lock").exists(),
        "write-free commands must not create state/activity.lock"
    );

    // Wrapped version refusal via older/newer state/instrukt.db must remain write-free.
    let normalize = |text: &str| {
        let base = env.home().parent().unwrap().to_path_buf();
        let resolved = base.canonicalize().unwrap();
        text.trim()
            .replace(&resolved.display().to_string(), "[TMP]")
            .replace(&base.display().to_string(), "[TMP]")
    };
    let state_db = state.join("instrukt.db");
    {
        let conn = Connection::open(&state_db).unwrap();
        conn.pragma_update(None, "user_version", 999_u32).unwrap();
    }
    let db_refused = env.run(repo.path(), ["todo", "list"]).failure();
    let db_err = String::from_utf8_lossy(&db_refused.get_output().stderr);
    insta::assert_snapshot!("wrapped-state-db-newer-stderr", normalize(&db_err));
    assert!(
        !state.join("activity.db").exists(),
        "wrapped StateDbError::Newer must not create state/activity.db"
    );
    assert!(
        !state.join("activity.lock").exists(),
        "wrapped StateDbError::Newer must not create state/activity.lock"
    );

    // Wrapped version refusal via older global instrukt.yaml must also remain write-free.
    std::fs::remove_file(&state_db).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        "schema_version: 17\n",
    )
    .unwrap();
    let cfg_refused = env
        .run(repo.path(), ["docs", "get", "ideas/concept/idea"])
        .failure();
    let cfg_err = String::from_utf8_lossy(&cfg_refused.get_output().stderr);
    insta::assert_snapshot!("wrapped-config-older-stderr", normalize(&cfg_err));
    assert!(
        !state.join("activity.db").exists(),
        "wrapped ConfigError::OlderSchema must not create state/activity.db"
    );
    assert!(
        !state.join("activity.lock").exists(),
        "wrapped ConfigError::OlderSchema must not create state/activity.lock"
    );
}

#[test]
fn store_fault_and_lock_contention_leave_governed_commands_unchanged() {
    let env = TestEnv::new();
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/domain/ideas/concept/idea.md",
            documented::snippet("concept", "Idea", "An idea.", "", &[], "A fact."),
        )],
    );
    documented::sync(&env, &repo);

    // Baseline clean output.
    let baseline = env
        .run(repo.path(), ["docs", "get", "ideas/concept/idea"])
        .success();
    let baseline_stdout = baseline.get_output().stdout.clone();
    let baseline_stderr = baseline.get_output().stderr.clone();

    // 1. Hold state/activity.lock exclusively — `docs get` must succeed with identical output.
    let lock_path = env.instrukt_home().join("state/activity.lock");
    let held = LockGuard::acquire(&lock_path, Duration::from_secs(1)).unwrap();
    let contended = env
        .run(repo.path(), ["docs", "get", "ideas/concept/idea"])
        .success();
    assert_eq!(contended.get_output().stdout, baseline_stdout);
    assert_eq!(contended.get_output().stderr, baseline_stderr);
    drop(held);

    // 2. Replace state/activity.db with a newer schema version — command stays identical.
    let activity_db = env.instrukt_home().join("state/activity.db");
    {
        let conn = Connection::open(&activity_db).unwrap();
        conn.pragma_update(None, "user_version", 99_u32).unwrap();
    }
    let newer_run = env
        .run(repo.path(), ["docs", "get", "ideas/concept/idea"])
        .success();
    assert_eq!(newer_run.get_output().stdout, baseline_stdout);
    assert_eq!(newer_run.get_output().stderr, baseline_stderr);

    // 3. Corrupt state/activity.db — command stays identical with zero stderr leakage.
    std::fs::write(&activity_db, b"not a sqlite database").unwrap();
    let corrupt_run = env
        .run(repo.path(), ["docs", "get", "ideas/concept/idea"])
        .success();
    assert_eq!(corrupt_run.get_output().stdout, baseline_stdout);
    assert_eq!(corrupt_run.get_output().stderr, baseline_stderr);
}

#[test]
fn governed_recording_keeps_pointers_not_payloads() {
    let env = TestEnv::new();
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/domain/ideas/concept/idea.md",
            documented::snippet(
                "concept",
                "Idea",
                "An idea.",
                "",
                &[],
                "SECRET_SNIPPET_BODY_TEXT",
            ),
        )],
    );
    documented::sync(&env, &repo);

    env.run(repo.path(), ["docs", "get", "ideas/concept/idea"])
        .success();
    env.run(
        repo.path(),
        [
            "workspace",
            "init",
            "research-ws",
            "--title",
            "SECRET_WORKSPACE_TITLE",
            "--summary",
            "SECRET_WORKSPACE_SUMMARY_PAYLOAD",
        ],
    )
    .success();
    // MCP call (fails because server isn't configured, still records pointer-only subject).
    env.run(
        env.home(),
        [
            "mcp",
            "call",
            "erp",
            "create_invoice",
            "--json",
            r#"{"token":"SUPER_SECRET_MCP_ARG"}"#,
        ],
    )
    .failure();

    let home = Home::at_user_home(env.home().to_path_buf());
    let snap = ActivityStore::read_all(&home).unwrap();
    use instrukt_todos::activity::{ActionOutcome, GovernedAction};
    let observed: Vec<_> = snap
        .governed_actions
        .iter()
        .filter(|r| r.action != GovernedAction::Sync)
        .map(|r| {
            (
                r.action,
                r.subject.as_deref(),
                r.outcome,
                r.result_ref.as_deref(),
            )
        })
        .collect();
    // Exact structural comparison proves every recorded field holds only
    // pointer-level identities and zero snippet bodies, workspace titles/summaries,
    // or MCP arguments.
    assert_eq!(
        observed,
        vec![
            (
                GovernedAction::DocsGet,
                Some("ideas/concept/idea"),
                ActionOutcome::Completed,
                None,
            ),
            (
                GovernedAction::WorkspaceInit,
                Some("research-ws"),
                ActionOutcome::Completed,
                Some("project/demo/research-ws"),
            ),
            (
                GovernedAction::McpCall,
                Some("erp/create_invoice"),
                ActionOutcome::Failed,
                None,
            ),
        ]
    );
}

// spec: project/instrukt/spec/feature/work/governed-activity UC-GA1
#[test]
fn focused_caller_admission_refusal_and_recording_with_silenced_logs() {
    let env = TestEnv::new();
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/domain/ideas/concept/idea.md",
            documented::snippet("concept", "Idea", "An idea.", "", &[], "A fact."),
        )],
    );
    documented::sync(&env, &repo);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let home = Home::at_user_home(env.home().to_path_buf());
    let company_slug = instrukt_core::ids::ProjectSlug::parse("acme").unwrap();
    let current_fp = instrukt_core::publication::EvalFingerprint::current(&home)
        .unwrap()
        .map(|f| f.fingerprint);
    {
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('rev-company','sdlc/procedure/handler','company:acme',1,'rev-company',?1,?2,'{}','t3:company-sess')",
                instrukt_core::state_db::rusqlite::params![
                    env.home().to_string_lossy(),
                    r#"{"role":"build-reviewer"}"#,
                ],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }
    // Establish the session's model via the runner attribution seam (`AD-6`),
    // so `eval query activity` resolves model identity without runtime I/O.
    use instrukt_runner::interfaces::{
        AttributionScope, SessionAttribution as _, SessionAttributionRecord,
    };
    instrukt_todos::activity::WorkSessionAttribution::new(home.clone()).record(
        &SessionAttributionRecord {
            session: instrukt_core::ids::SessionRef::parse("t3:company-sess").unwrap(),
            attributed_at: "2026-12-08T08:00:00Z".parse().unwrap(),
            role: instrukt_core::ids::RoleName::parse("build-reviewer").unwrap(),
            provider: Some("claudeAgent".into()),
            model: Some("claude-sonnet-5-5".into()),
            model_version: None,
            scope: AttributionScope::Company(company_slug.clone()),
            eval_fingerprint: current_fp.clone(),
        },
    );

    // Run commands with diagnostic logging completely silenced.
    env.instrukt(env.home())
        .env("INSTRUKT_LOG_LEVEL", "off")
        .env("T3CODE_THREAD_ID", "company-sess")
        .args(["docs", "get", "ideas/concept/idea"])
        .assert()
        .success();

    // Refused at admission: focused `build-reviewer` lacks `installation-write` for `install`.
    let refused = env
        .instrukt(env.home())
        .env("INSTRUKT_LOG_LEVEL", "off")
        .env("T3CODE_THREAD_ID", "company-sess")
        .args(["install", "--module", "conversations"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    insta::assert_snapshot!(
        stderr.trim(),
        @"instrukt: role `build-reviewer` (focused) cannot perform installation-write on install with its ungranted scope; return the required action to the dispatcher in your own output or assigned artifact"
    );

    // Examine the company's governed activity through `instrukt eval query activity --company acme --json`.
    let queried = env
        .instrukt(env.home())
        .args(["eval", "query", "activity", "--company", "acme", "--json"])
        .assert()
        .success();
    let json: serde_json::Value = serde_json::from_slice(&queried.get_output().stdout).unwrap();
    let entries = json["data"]["entries"].as_array().unwrap();
    let expected_model = serde_json::json!({
        "kind": "reported",
        "model": "claudeAgent",
        "version": "claude-sonnet-5-5"
    });
    assert!(
        entries.iter().any(|e| {
            e["action"] == "docs.get"
                && e["session"] == "t3:company-sess"
                && e["role"] == "build-reviewer"
                && e["model"] == expected_model
                && e["eval_fingerprint"].as_str() == current_fp.as_deref()
                && e["outcome"] == "completed"
        }),
        "expected completed docs.get entry with session/role/model/window: {entries:?}"
    );
    assert!(
        entries.iter().any(|e| {
            e["action"] == "install"
                && e["session"] == "t3:company-sess"
                && e["role"] == "build-reviewer"
                && e["model"] == expected_model
                && e["eval_fingerprint"].as_str() == current_fp.as_deref()
                && e["outcome"] == "refused"
                && e["code"] == "role_scope_refused"
        }),
        "expected refused install entry with role_scope_refused: {entries:?}"
    );
}

#[test]
fn producing_commands_record_result_ref_and_non_producing_leave_it_none() {
    use crate::fixtures::work::Project;
    use instrukt_todos::activity::{ActionOutcome, GovernedAction};

    let project = Project::new();
    let repo_path = project.repo.path();

    // Publish docs so `sync` and `docs get` run against a real project.
    project.repo.write(
        "docs/domain/ideas/concept/idea.md",
        &documented::snippet("concept", "Idea", "An idea.", "", &[], "A fact."),
    );
    project.repo.commit("docs: add idea");
    project.env.run(repo_path, ["sync"]).success();
    let head_before = project.repo.head();

    // Non-producing read: `docs get` leaves `result_ref == None`.
    project
        .env
        .run(repo_path, ["docs", "get", "ideas/concept/idea"])
        .success();

    // Producing workspace mutation: `workspace init` records `<scope>/<slug>`.
    project
        .env
        .run(
            repo_path,
            [
                "workspace",
                "init",
                "result-ref-ws",
                "--title",
                "Result Ref",
                "--summary",
                "Checks result_ref.",
            ],
        )
        .success();

    // Producing todo lifecycle: create, artifacts write, stamp.
    let create_out = project
        .env
        .run(
            repo_path,
            [
                "todo",
                "create",
                "ref-todo",
                "Verify result_ref recording.",
                "--kind",
                "feature",
                "--approved",
            ],
        )
        .success();
    let create_stdout = String::from_utf8_lossy(&create_out.get_output().stdout);
    let created_todo_id = create_stdout
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().last())
        .expect("todo create must print produced todo identity")
        .to_owned();
    project
        .env
        .run(
            repo_path,
            ["todo", "artifacts", "write", "ref-todo", "prd", "# PRD\n"],
        )
        .success();
    project
        .env
        .run(
            repo_path,
            [
                "todo",
                "artifacts",
                "write",
                "ref-todo",
                "prd-review-findings",
                "Approved.",
            ],
        )
        .success();
    project
        .env
        .instrukt(repo_path)
        .env("T3CODE_THREAD_ID", "prd-reviewer-1")
        .args([
            "todo",
            "stamp",
            "ref-todo",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ])
        .assert()
        .success();
    project
        .env
        .run(
            repo_path,
            [
                "todo",
                "stamp",
                "ref-todo",
                "--prd-approved",
                "--by",
                "human",
            ],
        )
        .success();
    // Non-producing todo read: `todo list` leaves `result_ref == None`.
    project.env.run(repo_path, ["todo", "list"]).success();

    // Producing commit in an authoring worktree: `repo commit --review` records the exact commit SHA.
    let wt_path = project.env.home().join("ref-todo-wt");
    project.repo.git([
        "worktree",
        "add",
        "-b",
        "ref-todo/work",
        wt_path.to_str().unwrap(),
    ]);
    std::fs::write(wt_path.join("hello.txt"), "hi\n").unwrap();
    instrukt_test_support::repo::git(&wt_path, ["add", "hello.txt"]).unwrap();
    let commit_out = project
        .env
        .run(
            &wt_path,
            [
                "repo",
                "commit",
                "--todo",
                "ref-todo",
                "--review",
                "-m",
                "chore: add hello",
            ],
        )
        .success();
    let commit_sha = String::from_utf8_lossy(&commit_out.get_output().stdout)
        .trim()
        .to_owned();
    assert_eq!(commit_sha.len(), 40);

    // Inspect recorded `result_ref` values through the CLI output boundary.
    let activity_out = project
        .env
        .run(repo_path, ["eval", "query", "activity", "--json"])
        .success();
    let activity_json: serde_json::Value =
        serde_json::from_slice(&activity_out.get_output().stdout).unwrap();
    let entries = activity_json["data"]["entries"].as_array().unwrap();

    let find_ref = |action: GovernedAction| -> Option<String> {
        let wanted = action.as_str();
        entries
            .iter()
            .rev()
            .find(|e| e["action"] == wanted && e["outcome"] == ActionOutcome::Completed.as_str())
            .unwrap_or_else(|| panic!("missing completed entry for {wanted}"))["result_ref"]
            .as_str()
            .map(ToOwned::to_owned)
    };

    // Exact runtime-produced identity checks (dynamic git SHAs and todo id).
    assert_eq!(
        find_ref(GovernedAction::Sync).as_deref(),
        Some(head_before.as_str())
    );
    assert_eq!(
        find_ref(GovernedAction::TodoCreate).as_deref(),
        Some(created_todo_id.as_str())
    );
    assert_eq!(
        find_ref(GovernedAction::RepoCommit).as_deref(),
        Some(commit_sha.as_str())
    );

    // Snapshot the full `(action, result_ref)` CLI surface with the three dynamic
    // identities normalized after exact equality verification above.
    let normalize = |value: Option<String>| -> Option<String> {
        value.map(|s| {
            s.replace(&head_before, "[HEAD_SHA]")
                .replace(&commit_sha, "[COMMIT_SHA]")
                .replace(&created_todo_id, "[TODO_ID]")
        })
    };
    let observed = serde_json::json!([
        {"action": "sync", "result_ref": normalize(find_ref(GovernedAction::Sync))},
        {"action": "workspace.init", "result_ref": normalize(find_ref(GovernedAction::WorkspaceInit))},
        {"action": "todo.create", "result_ref": normalize(find_ref(GovernedAction::TodoCreate))},
        {"action": "todo.artifacts.write", "result_ref": normalize(find_ref(GovernedAction::TodoArtifactsWrite))},
        {"action": "todo.stamp", "result_ref": normalize(find_ref(GovernedAction::TodoStamp))},
        {"action": "repo.commit", "result_ref": normalize(find_ref(GovernedAction::RepoCommit))},
        {"action": "docs.get", "result_ref": normalize(find_ref(GovernedAction::DocsGet))},
        {"action": "todo.list", "result_ref": normalize(find_ref(GovernedAction::TodoList))},
    ]);
    insta::assert_json_snapshot!("producing-commands-result-refs", observed);
}
