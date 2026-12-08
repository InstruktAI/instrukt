//! Integration tests for governed-activity recording, write-free preservation,
//! store-fault invariance, pointer-only hygiene, and company `eval-read`
//! confinement (`project/instrukt/spec/feature/work/governed-activity`).

use std::time::Duration;

use instrukt_core::fsx::LockGuard;
use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::Connection;
use instrukt_todos::activity::{ActivityStore, EntryScope};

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
            "schema_version: {}\nllm:\n  screening:\n    url: http://127.0.0.1:1/v1\n    model: test-screener\n",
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
    let state_db = state.join("instrukt.db");
    {
        let conn = Connection::open(&state_db).unwrap();
        conn.pragma_update(None, "user_version", 999_u32).unwrap();
    }
    let db_refused = env.run(repo.path(), ["todo", "list"]).failure();
    let db_err = String::from_utf8_lossy(&db_refused.get_output().stderr);
    assert!(
        db_err.contains("schema version 999"),
        "expected StateDbError::Newer refusal, got: {db_err}"
    );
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
        "schema_version: 9\n",
    )
    .unwrap();
    let cfg_refused = env
        .run(repo.path(), ["docs", "get", "ideas/concept/idea"])
        .failure();
    let cfg_err = String::from_utf8_lossy(&cfg_refused.get_output().stderr);
    assert!(
        cfg_err.contains("schema_version 9"),
        "expected ConfigError::OlderSchema refusal, got: {cfg_err}"
    );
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
    let serialized = format!("{:?}", snap.governed_actions);
    assert!(
        !serialized.contains("SECRET_SNIPPET_BODY_TEXT"),
        "snippet body leaked into activity store: {serialized}"
    );
    assert!(
        !serialized.contains("SECRET_WORKSPACE_TITLE"),
        "workspace title leaked into activity store: {serialized}"
    );
    assert!(
        !serialized.contains("SECRET_WORKSPACE_SUMMARY_PAYLOAD"),
        "workspace summary leaked into activity store: {serialized}"
    );
    assert!(
        !serialized.contains("SUPER_SECRET_MCP_ARG"),
        "MCP argument leaked into activity store: {serialized}"
    );

    assert!(snap.governed_actions.iter().any(|row| {
        row.action == "docs.get"
            && row.subject.as_deref() == Some("ideas/concept/idea")
            && row.outcome == "completed"
    }));
    assert!(snap.governed_actions.iter().any(|row| {
        row.action == "workspace.init"
            && row.subject.as_deref() == Some("research-ws")
            && row.outcome == "completed"
    }));
    assert!(snap.governed_actions.iter().any(|row| {
        row.action == "mcp.call" && row.subject.as_deref() == Some("erp/create_invoice")
    }));
}

#[test]
fn company_caller_eval_report_confinement_and_recording_with_silenced_logs() {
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
    {
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role) VALUES ('acme','slack','C1','conv-acme','t3:company-sess','company-agent')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    // Run commands with diagnostic logging completely silenced.
    env.instrukt(env.home())
        .env("INSTRUKT_LOG_LEVEL", "off")
        .env("T3CODE_THREAD_ID", "company-sess")
        .args(["docs", "get", "ideas/concept/idea"])
        .assert()
        .success();

    // Refused at admission: company caller asking for another computer on `eval report`.
    let refused = env
        .instrukt(env.home())
        .env("INSTRUKT_LOG_LEVEL", "off")
        .env("T3CODE_THREAD_ID", "company-sess")
        .args(["eval", "report", "--computer", "0123456789abcdef"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    assert!(
        stderr.contains("company `acme`"),
        "expected company confinement refusal, got: {stderr}"
    );

    let snap = ActivityStore::read_all(&home).unwrap();
    let company_slug = instrukt_core::ids::ProjectSlug::parse("acme").unwrap();
    assert!(
        snap.governed_actions.iter().any(|row| {
            row.action == "docs.get"
                && row.session_id.as_deref() == Some("t3:company-sess")
                && row.role.as_deref() == Some("company-agent")
                && row.scope == EntryScope::Company(company_slug.clone())
                && row.outcome == "completed"
                && row.eval_fingerprint.is_some()
        }),
        "expected completed docs.get recorded with company scope and fingerprint: {:?}",
        snap.governed_actions
    );
    assert!(
        snap.governed_actions.iter().any(|row| {
            row.action == "eval.report"
                && row.session_id.as_deref() == Some("t3:company-sess")
                && row.role.as_deref() == Some("company-agent")
                && row.scope == EntryScope::Company(company_slug.clone())
                && row.outcome == "refused"
                && row.code.as_deref() == Some("company_boundary_refused")
        }),
        "expected refused eval.report recorded with company_boundary_refused: {:?}",
        snap.governed_actions
    );
}
