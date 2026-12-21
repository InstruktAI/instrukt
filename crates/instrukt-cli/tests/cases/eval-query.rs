//! Integration tests for `instrukt eval query <lens>`
//! (`project/instrukt/spec/feature/work/eval-query`, `UC-EQ1`..`UC-EQ6`).

use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
use instrukt_core::publication::EvalFingerprint;
use instrukt_runner::interfaces::{
    AttributionScope, SessionAttribution as _, SessionAttributionRecord,
};
use instrukt_todos::activity::{
    ActionOutcome, ActivityStore, CaptureBatchWrite, CapturedSessionRow, EntryScope,
    GovernedAction, GovernedActionRow, OutcomeCode, RuntimeActKind, RuntimeActRow,
    RuntimeActStatus, WorkSessionAttribution,
};
use jiff::Timestamp;
use serde_json::Value;

use crate::common::TestEnv;
use crate::fixtures::documented;

macro_rules! ts {
    ($text:expr) => {
        $text.parse::<Timestamp>().unwrap()
    };
}

macro_rules! slug {
    ($name:expr) => {
        ProjectSlug::parse($name).unwrap()
    };
}

type ActSpec<'a> = (
    &'a str,
    RuntimeActKind,
    Option<&'a str>,
    RuntimeActStatus,
    Option<i32>,
    Timestamp,
);

fn record_act(
    home: &Home,
    session_id: &str,
    scope: EntryScope,
    provider: Option<&str>,
    model: Option<&str>,
    acts: &[ActSpec<'_>],
) -> Result<(), instrukt_todos::activity::ActivityError> {
    let updated_at = acts
        .iter()
        .map(|(_, _, _, _, _, at)| *at)
        .max()
        .unwrap_or(Timestamp::UNIX_EPOCH);
    let session = CapturedSessionRow {
        session_id: session_id.to_owned(),
        source: "t3:fixture".to_owned(),
        incarnation: "inc-1".to_owned(),
        scope,
        provider: provider.map(str::to_owned),
        model: model.map(str::to_owned),
        model_version: None,
        updated_at,
    };
    let act_rows: Vec<RuntimeActRow> = acts
        .iter()
        .map(
            |(item_id, kind, target, status, exit_code, at)| RuntimeActRow {
                session_id: session_id.to_owned(),
                native_item_id: (*item_id).to_owned(),
                kind: *kind,
                target: target.map(str::to_owned),
                status: *status,
                exit_code: *exit_code,
                occurred_at: *at,
            },
        )
        .collect();
    ActivityStore::commit_capture_batch(
        home,
        &CaptureBatchWrite {
            sessions: &[session],
            acts: &act_rows,
            examined: &[],
            position: None,
        },
    )
}

// spec: project/instrukt/spec/feature/work/eval-query UC-EQ1
#[test]
fn summary_lens_compares_behavior_across_doctrine_windows_and_models() {
    use crate::fixtures::runtime::FakeRuntime;
    use crate::fixtures::work as support;
    use crate::fixtures::workflow;
    use instrukt_core::config::PROJECT_SCHEMA_VERSION;

    let mut project = support::Project::with_runtime(Some("T3CODE_THREAD_ID"));
    let rt = FakeRuntime::new(&project.env, "t3", false);
    rt.open_session("w1-a");
    rt.open_session("w2-b");
    let set_session_model = |id: &str, provider: &str, model: &str| {
        let path = rt.state_dir().join(format!("{id}.json"));
        let mut thread: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        thread["providerInstanceId"] = provider.into();
        thread["model"] = model.into();
        std::fs::write(&path, serde_json::to_vec(&thread).unwrap()).unwrap();
    };
    set_session_model("w1-a", "claudeAgent", "claude-opus-4-6");
    set_session_model("w2-b", "codex", "gpt-5-4");

    // Publish doctrine window 1 (eval: true policy in crew flavor) and adopt demo.
    project.env.set_env("INSTRUKT_NOW", "2026-12-01T08:00:00Z");
    let flavor = workflow::Flavor::publish(&project.env);
    project.env.set_env("INSTRUKT_NOW", "2026-12-01T09:00:00Z");
    flavor.repo.write(
        "docs/domain/crew/policy/review.md",
        &documented::snippet(
            "policy",
            "Review",
            "A doctrine review policy.",
            "eval: true\n",
            &[],
            "Rule version one.\n",
        ),
    );
    flavor.republish(&project.env, "docs: publish eval rule v1");
    project.repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: true\n\
             github:\n  repository: {}\nworkflow:\n  domain: crew\n",
            support::REPOSITORY
        ),
    );
    project.repo.commit("select crew workflow");
    documented::sync(&project.env, &project.repo);

    let home = Home::at_user_home(project.env.home().to_path_buf());
    let fp1 = EvalFingerprint::current(&home)
        .unwrap()
        .unwrap()
        .fingerprint;

    let run_todo = |env: &TestEnv, repo: &std::path::Path, args: &[&str]| {
        env.instrukt(repo).arg("todo").args(args).assert().success();
    };
    let run_todo_as = |env: &TestEnv, repo: &std::path::Path, session: &str, args: &[&str]| {
        env.instrukt(repo)
            .env("T3CODE_THREAD_ID", session)
            .arg("todo")
            .args(args)
            .assert()
            .success();
    };

    // Window 1, model A (claudeAgent / claude-opus-4-6):
    // Real reviewed todo `alpha` (needs_work then approve => 1 todo, 2 stamps, 1 review, 2 rounds, 1 approved, 1 not_approved),
    // plus 1 refused governed action and 1 ungoverned-first runtime session (act at 10:01 < first governed action at 10:05).
    let attr = WorkSessionAttribution::new(home.clone());
    attr.record(&SessionAttributionRecord {
        session: SessionRef::parse("t3:w1-a").unwrap(),
        attributed_at: ts!("2026-12-02T10:00:00Z"),
        role: RoleName::parse("builder").unwrap(),
        provider: Some("claudeAgent".into()),
        model: Some("claude-opus-4-6".into()),
        model_version: None,
        scope: AttributionScope::Project(slug!("demo")),
        eval_fingerprint: Some(fp1.clone()),
    });
    attr.record(&SessionAttributionRecord {
        session: SessionRef::parse("t3:prd-author-1").unwrap(),
        attributed_at: ts!("2026-12-02T10:00:00Z"),
        role: RoleName::parse("todo-owner").unwrap(),
        provider: Some("claudeAgent".into()),
        model: Some("claude-opus-4-6".into()),
        model_version: None,
        scope: AttributionScope::Project(slug!("demo")),
        eval_fingerprint: Some(fp1.clone()),
    });
    project.env.set_env("T3CODE_THREAD_ID", "w1-a");
    project.env.set_env("INSTRUKT_NOW", "2026-12-02T10:05:00Z");
    let repo_path = project.repo.path();
    run_todo(
        &project.env,
        repo_path,
        &[
            "create",
            "alpha",
            "Alpha work item.",
            "--kind",
            "feature",
            "--approved",
        ],
    );
    run_todo_as(
        &project.env,
        repo_path,
        "prd-author-1",
        &["artifacts", "write", "alpha", "prd", "Alpha PRD v1."],
    );
    run_todo(
        &project.env,
        repo_path,
        &[
            "artifacts",
            "write",
            "alpha",
            "prd-review-findings",
            "Needs one fix.",
        ],
    );
    run_todo(
        &project.env,
        repo_path,
        &[
            "stamp",
            "alpha",
            "--verdict",
            "needs_work",
            "--phase",
            "prd_review",
        ],
    );
    run_todo_as(
        &project.env,
        repo_path,
        "prd-author-1",
        &["artifacts", "write", "alpha", "prd", "Alpha PRD v2."],
    );
    run_todo(
        &project.env,
        repo_path,
        &[
            "artifacts",
            "write",
            "alpha",
            "prd-review-findings",
            "Approved.",
        ],
    );
    run_todo(
        &project.env,
        repo_path,
        &[
            "stamp",
            "alpha",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
    ActivityStore::append_governed(
        &home,
        &GovernedActionRow {
            occurred_at: ts!("2026-12-02T10:06:00Z"),
            machine_id: "aaaaaaaaaaaaaaaa".into(),
            session_id: Some("t3:w1-a".into()),
            role: Some("builder".into()),
            human_involved: Some(false),
            scope: EntryScope::Project(slug!("demo")),
            eval_fingerprint: Some(fp1.clone()),
            action: GovernedAction::RepoCommit,
            subject: None,
            outcome: ActionOutcome::Refused,
            code: Some(OutcomeCode::RoleScopeRefused),
            result_ref: None,
        },
    )
    .unwrap();
    // Runtime act BEFORE the first governed action (10:01 < 10:05) => ungoverned_first!
    record_act(
        &home,
        "t3:w1-a",
        EntryScope::Project(slug!("demo")),
        Some("claudeAgent"),
        Some("claude-opus-4-6"),
        &[(
            "i1",
            RuntimeActKind::CommandExecution,
            Some("git status"),
            RuntimeActStatus::Completed,
            Some(0),
            ts!("2026-12-02T10:01:00Z"),
        )],
    )
    .unwrap();

    // Publish doctrine window 2.
    project.env.set_env("INSTRUKT_NOW", "2026-12-05T09:00:00Z");
    flavor.repo.write(
        "docs/domain/crew/policy/review.md",
        &documented::snippet(
            "policy",
            "Review",
            "A doctrine review policy.",
            "eval: true\n",
            &[],
            "Rule version two.\n",
        ),
    );
    flavor.republish(&project.env, "docs: publish eval rule v2");
    let fp2 = EvalFingerprint::current(&home)
        .unwrap()
        .unwrap()
        .fingerprint;
    assert_ne!(fp1, fp2);

    // Window 2, model B (codex / gpt-5-4):
    // Real reviewed todo `beta` (first-try approve => 1 todo, 1 stamp, 1 review, 1 round, 1 approved, 0 not_approved),
    // plus 1 failed governed action and 1 governed-first runtime session (act at 10:02 > first governed action at 10:01).
    attr.record(&SessionAttributionRecord {
        session: SessionRef::parse("t3:w2-b").unwrap(),
        attributed_at: ts!("2026-12-06T10:00:00Z"),
        role: RoleName::parse("builder").unwrap(),
        provider: Some("codex".into()),
        model: Some("gpt-5-4".into()),
        model_version: None,
        scope: AttributionScope::Project(slug!("demo")),
        eval_fingerprint: Some(fp2.clone()),
    });
    attr.record(&SessionAttributionRecord {
        session: SessionRef::parse("t3:prd-author-2").unwrap(),
        attributed_at: ts!("2026-12-06T10:00:00Z"),
        role: RoleName::parse("todo-owner").unwrap(),
        provider: Some("codex".into()),
        model: Some("gpt-5-4".into()),
        model_version: None,
        scope: AttributionScope::Project(slug!("demo")),
        eval_fingerprint: Some(fp2.clone()),
    });
    project.env.set_env("T3CODE_THREAD_ID", "w2-b");
    project.env.set_env("INSTRUKT_NOW", "2026-12-06T10:01:00Z");
    run_todo(
        &project.env,
        repo_path,
        &[
            "create",
            "beta",
            "Beta work item.",
            "--kind",
            "feature",
            "--approved",
        ],
    );
    run_todo_as(
        &project.env,
        repo_path,
        "prd-author-2",
        &["artifacts", "write", "beta", "prd", "Beta PRD v1."],
    );
    run_todo(
        &project.env,
        repo_path,
        &[
            "artifacts",
            "write",
            "beta",
            "prd-review-findings",
            "Approved first pass.",
        ],
    );
    run_todo(
        &project.env,
        repo_path,
        &[
            "stamp",
            "beta",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
    ActivityStore::append_governed(
        &home,
        &GovernedActionRow {
            occurred_at: ts!("2026-12-06T10:03:00Z"),
            machine_id: "aaaaaaaaaaaaaaaa".into(),
            session_id: Some("t3:w2-b".into()),
            role: Some("builder".into()),
            human_involved: Some(false),
            scope: EntryScope::Project(slug!("demo")),
            eval_fingerprint: Some(fp2.clone()),
            action: GovernedAction::TodoStamp,
            subject: Some("beta".into()),
            outcome: ActionOutcome::Failed,
            code: Some(OutcomeCode::Unknown),
            result_ref: None,
        },
    )
    .unwrap();
    // Runtime act AFTER the first governed action (10:02 > 10:01) => governed-first!
    record_act(
        &home,
        "t3:w2-b",
        EntryScope::Project(slug!("demo")),
        Some("codex"),
        Some("gpt-5-4"),
        &[(
            "i2",
            RuntimeActKind::CommandExecution,
            Some("cargo test"),
            RuntimeActStatus::Completed,
            Some(0),
            ts!("2026-12-06T10:02:00Z"),
        )],
    )
    .unwrap();

    // Run outside any git checkout (`project.env.home()`).
    let out = project
        .env
        .run(
            project.env.home(),
            ["eval", "query", "summary", "--project", "demo", "--json"],
        )
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let scopes = json["data"]["scopes"].as_array().unwrap();
    assert_eq!(scopes.len(), 1);
    let windows = scopes[0]["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 2);

    assert_eq!(windows[0]["fingerprint"], fp1);
    assert_eq!(windows[0]["process_changed_from_previous"], false);
    let m1 = &windows[0]["models"][0];
    assert_eq!(m1["model"]["model"], "claudeAgent");
    assert_eq!(m1["model"]["version"], "claude-opus-4-6");
    // Real delivery outcomes for window 1: 1 todo, 2 stamps, 1 review, 2 rounds, 1 approved, 1 not approved.
    assert_eq!(m1["delivery"]["todos"], 1);
    assert_eq!(m1["delivery"]["stamps"], 2);
    assert_eq!(m1["delivery"]["reviews"], 1);
    assert_eq!(m1["delivery"]["rounds"], 2);
    assert_eq!(m1["delivery"]["approved"], 1);
    assert_eq!(m1["delivery"]["not_approved"], 1);
    // Real governed actions (7 todo commands + 1 refused repo.commit = 8) + ungoverned-first session.
    assert_eq!(m1["behavior"]["governed_actions"], 8);
    assert_eq!(m1["behavior"]["refused_actions"], 1);
    assert_eq!(m1["refusal_rate"], 0.125);
    assert_eq!(m1["ungoverned_first_share"], 1.0);

    assert_eq!(windows[1]["fingerprint"], fp2);
    assert_eq!(windows[1]["process_changed_from_previous"], true);
    assert_eq!(windows[1]["model_changed_from_previous"], true);
    let m2 = &windows[1]["models"][0];
    assert_eq!(m2["model"]["model"], "codex");
    assert_eq!(m2["model"]["version"], "gpt-5-4");
    // Real delivery outcomes for window 2: 1 todo, 1 stamp, 1 review, 1 round, 1 approved, 0 not approved.
    assert_eq!(m2["delivery"]["todos"], 1);
    assert_eq!(m2["delivery"]["stamps"], 1);
    assert_eq!(m2["delivery"]["reviews"], 1);
    assert_eq!(m2["delivery"]["rounds"], 1);
    assert_eq!(m2["delivery"]["approved"], 1);
    assert_eq!(m2["delivery"]["not_approved"], 0);
    // Real governed actions (4 todo commands + 1 failed todo.stamp = 5) + governed-first session.
    assert_eq!(m2["behavior"]["governed_actions"], 5);
    assert_eq!(m2["behavior"]["failed_actions"], 1);
    assert_eq!(m2["failure_rate"], 0.2);
    assert_eq!(m2["ungoverned_first_share"], 0.0);

    // Readable text surface works cleanly too.
    let text_out = project
        .env
        .run(
            project.env.home(),
            ["eval", "query", "summary", "--project", "demo"],
        )
        .success();
    let text = String::from_utf8_lossy(&text_out.get_output().stdout);
    insta::assert_snapshot!("uc-eq1-summary-text", support::redact(&text));
}

// spec: project/instrukt/spec/feature/work/eval-query UC-EQ2
#[test]
fn activity_lens_groups_governed_actions_separately_for_projects_companies_and_global() {
    let env = TestEnv::new();
    let home = Home::at_user_home(env.home().to_path_buf());
    std::fs::create_dir_all(home.root()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
    )
    .unwrap();

    for (scope, action, outcome) in [
        (
            EntryScope::Project(slug!("demo")),
            GovernedAction::DocsGet,
            ActionOutcome::Completed,
        ),
        (
            EntryScope::Project(slug!("demo")),
            GovernedAction::DocsGet,
            ActionOutcome::Completed,
        ),
        (
            EntryScope::Company(slug!("acme")),
            GovernedAction::McpCall,
            ActionOutcome::Completed,
        ),
        (
            EntryScope::Company(slug!("acme")),
            GovernedAction::McpCall,
            ActionOutcome::Refused,
        ),
        (
            EntryScope::Global,
            GovernedAction::WorkspaceList,
            ActionOutcome::Completed,
        ),
    ] {
        ActivityStore::append_governed(
            &home,
            &GovernedActionRow {
                occurred_at: ts!("2026-12-08T10:00:00Z"),
                machine_id: "aaaaaaaaaaaaaaaa".into(),
                session_id: Some("t3:s1".into()),
                role: Some("builder".into()),
                human_involved: Some(false),
                scope,
                eval_fingerprint: Some("sha256:fp1".into()),
                action,
                subject: None,
                outcome,
                code: (outcome == ActionOutcome::Refused).then_some(OutcomeCode::RoleScopeRefused),
                result_ref: None,
            },
        )
        .unwrap();
    }

    let out = env
        .run(env.home(), ["eval", "query", "activity", "--json"])
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let groups = json["data"]["groups"].as_array().unwrap();
    assert_eq!(
        groups.len(),
        3,
        "project, company, and global stay separate"
    );
    assert!(groups.iter().any(|g| {
        g["scope"]["kind"] == "project"
            && g["scope"]["slug"] == "demo"
            && g["counts"][0]["action"] == "docs.get"
            && g["counts"][0]["completed"] == 2
    }));
    assert!(groups.iter().any(|g| {
        g["scope"]["kind"] == "company"
            && g["scope"]["slug"] == "acme"
            && g["counts"][0]["action"] == "mcp.call"
            && g["counts"][0]["completed"] == 1
            && g["counts"][0]["refused"] == 1
    }));
    // Lead L-9: global entries stay under explicit `global` group and are excluded by --project/--company.
    assert!(groups.iter().any(|g| {
        g["scope"]["kind"] == "global" && g["counts"][0]["action"] == "workspace.list"
    }));

    let proj_only = env
        .run(
            env.home(),
            ["eval", "query", "activity", "--project", "demo", "--json"],
        )
        .success();
    let proj_json: Value = serde_json::from_slice(&proj_only.get_output().stdout).unwrap();
    assert_eq!(proj_json["data"]["groups"].as_array().unwrap().len(), 1);
    assert_eq!(proj_json["data"]["groups"][0]["scope"]["slug"], "demo");
}

// spec: project/instrukt/spec/feature/work/eval-query UC-EQ3
#[test]
fn bypasses_lens_distinguishes_no_governed_actions_late_governed_and_preceding_steps() {
    let env = TestEnv::new();
    let home = Home::at_user_home(env.home().to_path_buf());
    std::fs::create_dir_all(home.root()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
    )
    .unwrap();

    // Session 1: attributed by runner (NOT a governed step!), ran command + web search with NO governed actions.
    WorkSessionAttribution::new(home.clone()).record(&SessionAttributionRecord {
        session: SessionRef::parse("t3:s-none").unwrap(),
        attributed_at: ts!("2026-12-08T09:59:00Z"),
        role: RoleName::parse("builder").unwrap(),
        provider: Some("claudeAgent".into()),
        model: Some("claude-sonnet-5-5".into()),
        model_version: None,
        scope: AttributionScope::Project(slug!("demo")),
        eval_fingerprint: Some("sha256:fp1".into()),
    });
    record_act(
        &home,
        "t3:s-none",
        EntryScope::Project(slug!("demo")),
        Some("claudeAgent"),
        Some("claude-sonnet-5-5"),
        &[
            (
                "n1",
                RuntimeActKind::CommandExecution,
                Some("git status"),
                RuntimeActStatus::Completed,
                Some(0),
                ts!("2026-12-08T10:00:00Z"),
            ),
            (
                "n2",
                RuntimeActKind::WebSearch,
                None,
                RuntimeActStatus::Completed,
                None,
                ts!("2026-12-08T10:01:00Z"),
            ),
        ],
    )
    .unwrap();

    // Session 2: listed workspaces BEFORE changing a workspace file.
    ActivityStore::append_governed(
        &home,
        &GovernedActionRow {
            occurred_at: ts!("2026-12-08T10:00:00Z"),
            machine_id: "aaaaaaaaaaaaaaaa".into(),
            session_id: Some("t3:s-preceded".into()),
            role: Some("builder".into()),
            human_involved: Some(false),
            scope: EntryScope::Project(slug!("demo")),
            eval_fingerprint: Some("sha256:fp1".into()),
            action: GovernedAction::WorkspaceList,
            subject: Some("project:demo".into()),
            outcome: ActionOutcome::Completed,
            code: None,
            result_ref: None,
        },
    )
    .unwrap();
    record_act(
        &home,
        "t3:s-preceded",
        EntryScope::Project(slug!("demo")),
        None,
        None,
        &[(
            "p1",
            RuntimeActKind::FileChange,
            Some("workspaces/project/demo/notes/index.md"),
            RuntimeActStatus::Completed,
            None,
            ts!("2026-12-08T10:02:00Z"),
        )],
    )
    .unwrap();

    // Session 3 (F-5 closure): acted BEFORE its first governed action, but DID take a governed action later.
    record_act(
        &home,
        "t3:s-late",
        EntryScope::Project(slug!("demo")),
        None,
        None,
        &[(
            "l1",
            RuntimeActKind::CommandExecution,
            Some("cargo check"),
            RuntimeActStatus::Completed,
            Some(0),
            ts!("2026-12-08T10:00:00Z"),
        )],
    )
    .unwrap();
    ActivityStore::append_governed(
        &home,
        &GovernedActionRow {
            occurred_at: ts!("2026-12-08T10:05:00Z"),
            machine_id: "aaaaaaaaaaaaaaaa".into(),
            session_id: Some("t3:s-late".into()),
            role: Some("builder".into()),
            human_involved: Some(false),
            scope: EntryScope::Project(slug!("demo")),
            eval_fingerprint: Some("sha256:fp1".into()),
            action: GovernedAction::DocsGet,
            subject: Some("ideas/policy/rule".into()),
            outcome: ActionOutcome::Completed,
            code: None,
            result_ref: None,
        },
    )
    .unwrap();

    let out = env
        .run(env.home(), ["eval", "query", "bypasses", "--json"])
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(json["data"]["runtime_activity_available"], true);
    let no_gov = json["data"]["sessions_with_no_governed_actions"]
        .as_array()
        .unwrap();
    assert_eq!(no_gov, &vec![Value::String("t3:s-none".into())]);

    let sessions = json["data"]["sessions"].as_array().unwrap();
    let s_none = sessions
        .iter()
        .find(|s| s["session"] == "t3:s-none")
        .unwrap();
    assert_eq!(s_none["no_governed_actions"], true);
    assert_eq!(
        s_none["preceding_by_kind"]["command_execution"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let s_prec = sessions
        .iter()
        .find(|s| s["session"] == "t3:s-preceded")
        .unwrap();
    assert_eq!(s_prec["no_governed_actions"], false);
    assert_eq!(
        s_prec["preceding_by_kind"]["file_change"],
        serde_json::json!(["workspace.list"])
    );

    let s_late = sessions
        .iter()
        .find(|s| s["session"] == "t3:s-late")
        .unwrap();
    assert_eq!(
        s_late["no_governed_actions"], false,
        "late governed action must NOT be lumped into no_governed_actions"
    );
    assert_eq!(
        s_late["preceding_by_kind"]["command_execution"],
        serde_json::json!([])
    );
}

// spec: project/instrukt/spec/feature/work/eval-query UC-EQ4
#[test]
fn workspaces_lens_reports_unextracted_workspaces_with_reuse_and_excludes_promoted() {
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
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
    )
    .unwrap();

    // Create two project workspaces: one unextracted, one promoted (extracted).
    env.run(
        repo.path(),
        [
            "workspace",
            "init",
            "active-research",
            "--title",
            "Active Research",
            "--summary",
            "Unextracted findings",
        ],
    )
    .success();
    env.run(
        repo.path(),
        [
            "workspace",
            "init",
            "extracted-notes",
            "--title",
            "Extracted Notes",
            "--summary",
            "Already extracted",
        ],
    )
    .success();
    env.run(
        repo.path(),
        [
            "workspace",
            "record",
            "extracted-notes",
            "--note",
            "index.md",
            "--produced",
            "ideas/concept/idea",
        ],
    )
    .success();

    // Read & update `active-research` across multiple sessions (including a
    // repository-read record, which is not an extraction) + record runtime file change on its files.
    for (sess, cmd) in [
        ("s-ws-1", vec!["workspace", "show", "active-research"]),
        ("s-ws-2", vec!["workspace", "show", "active-research"]),
        (
            "s-ws-2",
            vec![
                "workspace",
                "update",
                "active-research",
                "--summary",
                "Updated findings",
            ],
        ),
        (
            "s-ws-2",
            vec![
                "workspace",
                "record",
                "active-research",
                "--repo",
                "code.example/team/source",
                "--revision",
                "0123456789abcdef0123456789abcdef01234567",
            ],
        ),
    ] {
        env.instrukt(repo.path())
            .env("T3CODE_THREAD_ID", sess)
            .args(&cmd)
            .assert()
            .success();
    }
    let home = Home::at_user_home(env.home().to_path_buf());
    record_act(
        &home,
        "t3:s-ws-3",
        EntryScope::Project(slug!("demo")),
        None,
        None,
        &[(
            "ws-f1",
            RuntimeActKind::FileChange,
            Some("workspaces/project/demo/active-research/notes.md"),
            RuntimeActStatus::Completed,
            None,
            ts!("2026-12-08T10:10:00Z"),
        )],
    )
    .unwrap();

    let out = env
        .run(
            env.home(),
            ["eval", "query", "workspaces", "--project", "demo", "--json"],
        )
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let workspaces = json["data"]["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1, "extracted workspace must be excluded");
    let ws = &workspaces[0];
    assert_eq!(ws["slug"], "active-research");
    assert_eq!(ws["governed_reads"], 2);
    assert_eq!(ws["governed_updates"], 3); // init + update + record
    assert_eq!(ws["runtime_file_acts"], 1);
    assert_eq!(ws["distinct_sessions"], 3);
}

// spec: project/instrukt/spec/feature/work/eval-query UC-EQ5
#[test]
fn docs_lens_reports_read_counts_current_unread_and_earlier_window_limitation() {
    let env = TestEnv::new();
    let repo = documented::project(
        &env,
        "demo",
        &[
            (
                "docs/domain/ideas/index.yaml",
                "description: Ideas domain.\ncompression: off\nexpanded: [ideas/concept/domain-expanded]\nlisted: [ideas/concept/read-one, ideas/concept/unread-one, ideas/concept/closure-dep, ideas/concept/closure-root]\n"
                    .to_owned(),
            ),
            (
                "docs/domain/ideas/concept/domain-expanded.md",
                documented::snippet(
                    "concept",
                    "Domain Expanded",
                    "Delivered via --domain.",
                    "eval: true\n",
                    &[],
                    "Domain expanded body.\n",
                ),
            ),
            (
                "docs/domain/ideas/concept/read-one.md",
                documented::snippet(
                    "concept",
                    "Read One",
                    "A read snippet.",
                    "eval: true\n",
                    &[],
                    "Body one.\n",
                ),
            ),
            (
                "docs/domain/ideas/concept/closure-dep.md",
                documented::snippet(
                    "concept",
                    "Closure Dep",
                    "Transitive prerequisite loaded by --closure.",
                    "eval: true\n",
                    &[],
                    "Closure dependency body.\n",
                ),
            ),
            (
                "docs/domain/ideas/concept/closure-root.md",
                documented::snippet(
                    "concept",
                    "Closure Root",
                    "Root snippet requiring closure-dep.",
                    "eval: true\n",
                    &["- ideas/concept/closure-dep"],
                    "Closure root body.\n",
                ),
            ),
            (
                "docs/domain/ideas/concept/unread-one.md",
                documented::snippet(
                    "concept",
                    "Unread One",
                    "An unread snippet.",
                    "eval: true\n",
                    &[],
                    "Body two.\n",
                ),
            ),
        ],
    );
    documented::sync(&env, &repo);
    let home = Home::at_user_home(env.home().to_path_buf());
    let current_fp = EvalFingerprint::current(&home)
        .unwrap()
        .unwrap()
        .fingerprint;

    // Direct reads.
    env.run(repo.path(), ["docs", "get", "ideas/concept/read-one"])
        .success();
    env.run(repo.path(), ["docs", "get", "ideas/concept/read-one"])
        .success();
    // Domain read: delivers `ideas/concept/domain-expanded`, NOT a synthetic `domain:ideas` entry.
    env.run(repo.path(), ["docs", "get", "--domain", "ideas"])
        .success();
    // Closure read: delivers BOTH `ideas/concept/closure-root` AND prerequisite `ideas/concept/closure-dep`.
    env.run(
        repo.path(),
        ["docs", "get", "ideas/concept/closure-root", "--closure"],
    )
    .success();

    // Also record a company-scoped read of `ideas/concept/unread-one` (the snippet
    // `demo` did NOT read) in the current window to prove company reads never pool
    // with or alter a project's read counts or unread list, and vice versa.
    ActivityStore::append_governed(
        &home,
        &GovernedActionRow {
            occurred_at: ts!("2026-12-08T10:00:00Z"),
            machine_id: "aaaaaaaaaaaaaaaa".into(),
            session_id: Some("t3:company-sess".into()),
            role: Some("company-agent".into()),
            human_involved: Some(false),
            scope: EntryScope::Company(slug!("acme")),
            eval_fingerprint: Some(current_fp.clone()),
            action: GovernedAction::DocsGet,
            subject: Some("ideas/concept/unread-one".into()),
            outcome: ActionOutcome::Completed,
            code: None,
            result_ref: None,
        },
    )
    .unwrap();

    // Also insert one read from an earlier window in project `demo`.
    ActivityStore::append_governed(
        &home,
        &GovernedActionRow {
            occurred_at: ts!("2026-11-01T10:00:00Z"),
            machine_id: "aaaaaaaaaaaaaaaa".into(),
            session_id: Some("t3:old".into()),
            role: Some("builder".into()),
            human_involved: Some(false),
            scope: EntryScope::Project(slug!("demo")),
            eval_fingerprint: Some("sha256:earlier-window".into()),
            action: GovernedAction::DocsGet,
            subject: Some("ideas/concept/read-one".into()),
            outcome: ActionOutcome::Completed,
            code: None,
            result_ref: None,
        },
    )
    .unwrap();

    // Unnarrowed current window groups by project and company separately,
    // never pools company reads into project counts or unread lists, and never
    // invents a `domain:ideas` snippet.
    let out = env
        .run(
            env.home(),
            ["eval", "query", "docs", "--window", &current_fp, "--json"],
        )
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let scopes = json["data"]["scopes"].as_array().unwrap();
    assert_eq!(scopes.len(), 2);

    let demo_scope = scopes
        .iter()
        .find(|s| s["scope"] == serde_json::json!({"kind": "project", "slug": "demo"}))
        .expect("project demo scope group");
    assert_eq!(demo_scope["windows"].as_array().unwrap().len(), 1);
    assert_eq!(demo_scope["windows"][0]["is_current"], true);
    assert_eq!(
        demo_scope["windows"][0]["reads"],
        serde_json::json!([
            {"snippet": "ideas/concept/read-one", "reads": 2},
            {"snippet": "ideas/concept/closure-dep", "reads": 1},
            {"snippet": "ideas/concept/closure-root", "reads": 1},
            {"snippet": "ideas/concept/domain-expanded", "reads": 1}
        ])
    );
    assert_eq!(
        demo_scope["windows"][0]["unread"],
        serde_json::json!(["ideas/concept/unread-one"]),
        "company read of unread-one must not remove it from project demo's unread list"
    );

    let acme_scope = scopes
        .iter()
        .find(|s| s["scope"] == serde_json::json!({"kind": "company", "slug": "acme"}))
        .expect("company acme scope group");
    assert_eq!(acme_scope["windows"].as_array().unwrap().len(), 1);
    assert_eq!(acme_scope["windows"][0]["is_current"], true);
    assert_eq!(
        acme_scope["windows"][0]["reads"],
        serde_json::json!([
            {"snippet": "ideas/concept/unread-one", "reads": 1}
        ])
    );
    assert_eq!(
        acme_scope["windows"][0]["unread"],
        serde_json::json!([
            "ideas/concept/closure-dep",
            "ideas/concept/closure-root",
            "ideas/concept/domain-expanded",
            "ideas/concept/read-one"
        ]),
        "project demo reads must not remove snippets from company acme's unread list"
    );

    // Readable unnarrowed output shows project and company sections separately.
    let readable = env
        .run(
            env.home(),
            ["eval", "query", "docs", "--window", &current_fp],
        )
        .success();
    let readable_text =
        String::from_utf8_lossy(&readable.get_output().stdout).replace(&current_fp, "[CURRENT_FP]");
    insta::assert_snapshot!("uc-eq5-docs-scoped-text", readable_text);

    // Narrowed `--project demo` and `--company acme` return only their own scope.
    let only_demo = env
        .run(
            env.home(),
            [
                "eval",
                "query",
                "docs",
                "--project",
                "demo",
                "--window",
                &current_fp,
                "--json",
            ],
        )
        .success();
    let only_demo_json: Value = serde_json::from_slice(&only_demo.get_output().stdout).unwrap();
    assert_eq!(
        only_demo_json["data"]["scopes"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        only_demo_json["data"]["scopes"][0]["scope"],
        serde_json::json!({"kind": "project", "slug": "demo"})
    );

    let only_acme = env
        .run(
            env.home(),
            [
                "eval",
                "query",
                "docs",
                "--company",
                "acme",
                "--window",
                &current_fp,
                "--json",
            ],
        )
        .success();
    let only_acme_json: Value = serde_json::from_slice(&only_acme.get_output().stdout).unwrap();
    assert_eq!(
        only_acme_json["data"]["scopes"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        only_acme_json["data"]["scopes"][0]["scope"],
        serde_json::json!({"kind": "company", "slug": "acme"})
    );

    // Earlier window omits unread list and states the limitation.
    let earlier = env
        .run(
            env.home(),
            [
                "eval",
                "query",
                "docs",
                "--window",
                "sha256:earlier-window",
                "--json",
            ],
        )
        .success();
    let earlier_json: Value = serde_json::from_slice(&earlier.get_output().stdout).unwrap();
    let earlier_scopes = earlier_json["data"]["scopes"].as_array().unwrap();
    assert_eq!(earlier_scopes.len(), 1);
    assert_eq!(
        earlier_scopes[0]["scope"],
        serde_json::json!({"kind": "project", "slug": "demo"})
    );
    assert!(earlier_scopes[0]["windows"][0].get("unread").is_none());
    insta::assert_json_snapshot!(
        "uc-eq5-earlier-window-limitations",
        earlier_json["limitations"]
    );
}

// spec: project/instrukt/spec/feature/work/eval-query UC-EQ6
#[test]
fn refusals_lens_groups_refused_actions_by_action_role_window_and_code() {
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
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
    )
    .unwrap();
    let home = Home::at_user_home(env.home().to_path_buf());
    let current_fp = EvalFingerprint::current(&home)
        .unwrap()
        .unwrap()
        .fingerprint;
    {
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('rev-ref','sdlc/procedure/handler','project:demo',1,'rev-ref',?1,?2,'{}','t3:reviewer-ref')",
                instrukt_core::state_db::rusqlite::params![
                    repo.path().to_string_lossy(),
                    r#"{"role":"build-reviewer"}"#,
                ],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    // Trigger two focused admission refusals under the current doctrine window.
    for _ in 0..2 {
        env.instrukt(env.home())
            .env("T3CODE_THREAD_ID", "reviewer-ref")
            .args(["install", "--module", "conversations"])
            .assert()
            .failure();
    }

    let out = env
        .run(env.home(), ["eval", "query", "refusals", "--json"])
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let groups = json["data"]["groups"].as_array().unwrap();
    assert!(
        groups.iter().any(|g| {
            g["action"] == "install"
                && g["role"] == "build-reviewer"
                && g["eval_fingerprint"] == current_fp
                && g["outcome"] == "refused"
                && g["code"] == "role_scope_refused"
                && g["count"] == 2
        }),
        "expected grouped refusal count=2 for build-reviewer: {groups:?}"
    );
}

#[test]
fn unsupported_runtime_states_limitation_and_never_fabricates_zero() {
    let env = TestEnv::new();
    let home = Home::at_user_home(env.home().to_path_buf());
    std::fs::create_dir_all(home.root()).unwrap();
    // No runtime configured => no BehavioralActivity capability.
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"),
    )
    .unwrap();
    ActivityStore::append_governed(
        &home,
        &GovernedActionRow {
            occurred_at: ts!("2026-12-08T10:00:00Z"),
            machine_id: "aaaaaaaaaaaaaaaa".into(),
            session_id: Some("t3:s1".into()),
            role: Some("builder".into()),
            human_involved: Some(false),
            scope: EntryScope::Project(slug!("demo")),
            eval_fingerprint: Some("sha256:fp1".into()),
            action: GovernedAction::DocsGet,
            subject: Some("ideas/concept/idea".into()),
            outcome: ActionOutcome::Completed,
            code: None,
            result_ref: None,
        },
    )
    .unwrap();

    let summary_out = env
        .run(env.home(), ["eval", "query", "summary", "--json"])
        .success();
    let summary: Value = serde_json::from_slice(&summary_out.get_output().stdout).unwrap();
    let row = &summary["data"]["scopes"][0]["windows"][0]["models"][0];
    assert!(row["behavior"].get("runtime_sessions").is_none());
    assert!(row["ungoverned_first_share"].is_null());
    insta::assert_json_snapshot!(
        "unsupported-runtime-summary-limitations",
        summary["limitations"]
    );

    let bypasses_out = env
        .run(env.home(), ["eval", "query", "bypasses", "--json"])
        .success();
    let bypasses: Value = serde_json::from_slice(&bypasses_out.get_output().stdout).unwrap();
    assert_eq!(bypasses["data"]["runtime_activity_available"], false);
    insta::assert_json_snapshot!(
        "unsupported-runtime-bypasses-limitations",
        bypasses["limitations"]
    );
}

#[test]
fn company_environment_never_contacts_fleet_and_confines_to_own_company() {
    let env = TestEnv::new();
    let home = Home::at_user_home(env.home().to_path_buf());
    std::fs::create_dir_all(home.root()).unwrap();
    // Mark this home as a company environment for `acme` AND configure an
    // unreachable NATS endpoint to prove the company home never touches it.
    std::fs::write(env.home().join("company.yaml"), "company: acme\n").unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nnats:\n  local: {{url: 'nats://127.0.0.1:1'}}\n  cluster: {{url: 'nats://127.0.0.1:1'}}\n"
        ),
    )
    .unwrap();

    for (scope, action) in [
        (EntryScope::Company(slug!("acme")), GovernedAction::DocsGet),
        (
            EntryScope::Company(slug!("otherco")),
            GovernedAction::DocsGet,
        ),
        (
            EntryScope::Project(slug!("demo")),
            GovernedAction::RepoCommit,
        ),
    ] {
        ActivityStore::append_governed(
            &home,
            &GovernedActionRow {
                occurred_at: ts!("2026-12-08T10:00:00Z"),
                machine_id: "aaaaaaaaaaaaaaaa".into(),
                session_id: Some("t3:s-co".into()),
                role: Some("company-agent".into()),
                human_involved: Some(false),
                scope,
                eval_fingerprint: Some("sha256:fp-co".into()),
                action,
                subject: Some("s".into()),
                outcome: ActionOutcome::Completed,
                code: None,
                result_ref: None,
            },
        )
        .unwrap();
    }

    let out = env
        .run(env.home(), ["eval", "query", "activity", "--json"])
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let groups = json["data"]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["scope"]["kind"], "company");
    assert_eq!(groups[0]["scope"]["slug"], "acme");
    insta::assert_json_snapshot!("company-env-activity-limitations", json["limitations"]);

    let named_out = env
        .run(
            env.home(),
            [
                "eval",
                "query",
                "activity",
                "--computer",
                "bbbbbbbbbbbbbbbb",
                "--json",
            ],
        )
        .success();
    let named_json: Value = serde_json::from_slice(&named_out.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(
        "company-env-named-computer-limitations",
        named_json["limitations"]
    );
}

#[test]
fn summary_lens_surfaces_missing_checkout_and_unreadable_publication_limitations() {
    let env = TestEnv::new();
    let repo = documented::project(&env, "demo", &[]);
    let repo_display = repo.path().canonicalize().unwrap().display().to_string();
    documented::sync(&env, &repo);

    // Remove the synced project checkout so the work reader reports CheckoutMissing.
    std::fs::remove_dir_all(repo.path()).unwrap();

    let out = env
        .run(
            env.home(),
            ["eval", "query", "summary", "--project", "demo", "--json"],
        )
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let missing_checkout_lims: Vec<String> = json["limitations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().replace(&repo_display, "[REPO]"))
        .collect();
    insta::assert_json_snapshot!(
        "summary-missing-checkout-limitations",
        missing_checkout_lims
    );

    // Filtering to another project omits demo's project limitation.
    let other_out = env
        .run(
            env.home(),
            ["eval", "query", "summary", "--project", "other", "--json"],
        )
        .success();
    let other_json: Value = serde_json::from_slice(&other_out.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(
        "summary-other-project-limitations",
        other_json["limitations"]
    );

    // Corrupting publication state surfaces PublicationUnreadable in summary limitations.
    let home = Home::at_user_home(env.home().to_path_buf());
    let pub_file = home.publication_state_dir().join("demo.yaml");
    std::fs::write(&pub_file, "not: [valid: yaml").unwrap();
    let corrupt_out = env
        .run(env.home(), ["eval", "query", "summary", "--json"])
        .success();
    let corrupt_json: Value = serde_json::from_slice(&corrupt_out.get_output().stdout).unwrap();
    let corrupt_lims: Vec<String> = corrupt_json["limitations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v.as_str()
                .unwrap()
                .replace(&pub_file.display().to_string(), "[PUB_FILE]")
        })
        .collect();
    insta::assert_json_snapshot!("summary-unreadable-publication-limitations", corrupt_lims);
}
