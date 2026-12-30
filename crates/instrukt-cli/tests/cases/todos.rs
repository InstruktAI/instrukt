//! `project/instrukt/spec/feature/work/todos`: project work recorded
//! as todos with explicit kinds, and withdrawn work recovered under its
//! identity.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::common;
use crate::fixtures::work as support;
use crate::fixtures::workflow::Crew;
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_todos::evidence::artifact_names;
use support::{Project, redact, stdout};

/// The identity a `create` reported (its last word).
fn identity(created: &str) -> String {
    created
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .last()
        .unwrap()
        .to_owned()
}

// spec: project/instrukt/spec/feature/work/todos UC-TD4
#[test]
fn a_reused_name_gives_the_new_work_and_earlier_work_is_reached_by_its_address() {
    let project = Project::new();
    let head = project.repo.head();
    project.create("parser-depth", "change", "Track list depth in the parser.");
    project.ok(["deliver", "parser-depth", "--commit", &head]);
    project.create("parser-depth", "change", "Track table depth in the parser.");
    let lexer = identity(&project.create("lexer-depth", "change", "Count depth in the lexer."));
    project.ok(["deliver", "lexer-depth", "--commit", &head]);

    let reused = project.ok(["show", "parser-depth"]);
    let refused = project.todo(["show", "lexer-depth"]).failure();
    let address = format!("lexer-depth@{}", &lexer[..8]);
    let earlier = project.ok(["show", &address]);

    insta::assert_snapshot!(
        "reused-name",
        redact(&format!(
            "{reused}---\n{}---\n{earlier}",
            String::from_utf8_lossy(&refused.get_output().stderr)
        ))
        .replace(&lexer[..8], "<prefix>")
    );
}

// spec: project/instrukt/spec/feature/work/todos UC-TD5
#[test]
fn withdrawal_releases_the_working_copy_and_branch_and_refuses_while_work_would_be_lost() {
    let project = Project::new();
    let id = identity(&project.create("nested-lists", "change", "Keep nested list depth."));
    project.ok([
        "artifacts",
        "write",
        "nested-lists",
        "implementation-plan",
        "1. Track depth in the parser.",
    ]);
    let copy = project.env.path("demo-nested-lists");
    project.repo.git([
        "worktree",
        "add",
        "--quiet",
        "-b",
        "nested-lists",
        copy.to_str().unwrap(),
    ]);
    std::fs::write(copy.join("parser.rs"), "fn parse() {}\n").unwrap();
    project.env.git(&copy, ["add", "--all"]);
    project
        .env
        .git(&copy, ["commit", "--quiet", "-m", "Track list depth"]);
    project
        .env
        .instrukt(&copy)
        .args(["todo", "stamp", "nested-lists", "--build-started"])
        .assert()
        .success();

    // The developer withdraws from inside the todo's own working copy, which
    // has its branch checked out: the copy, the project's workspace and the
    // branch are still the ones released.
    let remove = || {
        project
            .env
            .instrukt(&copy)
            .args(["todo", "remove", "nested-lists"])
            .assert()
    };
    std::fs::write(copy.join("draft.rs"), "// unfinished\n").unwrap();
    let uncommitted = remove().failure();
    std::fs::remove_file(copy.join("draft.rs")).unwrap();
    let workspace = project.repo.path().join(".instrukt/workspace/nested-lists");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("report.md"), "results\n").unwrap();
    let busy = remove().failure();
    std::fs::remove_file(workspace.join("report.md")).unwrap();

    let withdrawn = stdout(&remove().success());
    let shown = project.ok(["show", &format!("nested-lists@{}", &id[..8])]);

    let base = project.env.path("").display().to_string();
    insta::assert_snapshot!(
        "withdrawn-without-loss",
        redact(&format!(
            "{}---\n{}---\n{withdrawn}---\n{shown}",
            String::from_utf8_lossy(&uncommitted.get_output().stderr),
            String::from_utf8_lossy(&busy.get_output().stderr),
        ))
        .replace(base.trim_end_matches('/'), "[TMP]")
    );
    assert!(!copy.exists(), "the working copy is released");
    assert!(!workspace.exists(), "the empty workspace is removed");
    assert!(
        project
            .repo
            .git(["branch", "--list", "nested-lists"])
            .is_empty(),
        "the branch is released"
    );
}

#[test]
fn create_shows_the_filing_questions_without_recording_work() {
    let project = Project::new();
    let questions = project.ok([
        "create",
        "nested-lists",
        "Keep the depth of nested lists when parsing Markdown.",
        "--kind",
        "feature",
    ]);
    insta::assert_snapshot!(project.ok(["list"]), @"no todos");
    insta::assert_snapshot!("todo-create-questions", questions);
}

// spec: project/instrukt/spec/feature/work/todos UC-TD1
#[test]
fn a_request_filed_with_its_kind_is_retained_as_a_todo_with_a_durable_identity() {
    let project = Project::new();

    let filed = project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );
    let shown = project.ok(["show", "nested-lists"]);
    let _listed = project.ok(["list"]);
    assert!(
        project.github.requests().unwrap().is_empty(),
        "todo create, show, and list must not contact GitHub"
    );

    insta::assert_snapshot!("recorded", redact(&format!("{filed}---\n{shown}")));
}

// spec: project/instrukt/spec/feature/work/todos UC-TD2
#[test]
fn withdrawn_work_is_recoverable_with_its_intent_and_evidence_until_the_window_passes() {
    let mut project = Project::new();
    let created = project.create(
        "nested-lists",
        "feature",
        "Keep the depth of nested lists when parsing Markdown.",
    );
    let id = identity(&created);
    let evidence = "Lists keep their depth through parse and render.";
    project.ok(["artifacts", "write", "nested-lists", "prd", evidence]);
    let withdrawn = project.ok(["remove", "nested-lists"]);

    let restored = project.ok(["reactivate", "nested-lists"]);
    let shown = project.ok(["show", "nested-lists"]);
    let recovered_evidence = project.ok(["artifacts", "read", "nested-lists", "prd"]);
    insta::assert_snapshot!(
        "restored",
        redact(&format!(
            "{created}---\n{withdrawn}---\n{restored}---\n{shown}---\n{recovered_evidence}"
        ))
    );

    project.ok(["remove", "nested-lists"]);
    // Eight days after the second withdrawal: past the seven-day recovery window.
    let later =
        jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() + 8 * 86_400).unwrap();
    project.env.set_env("INSTRUKT_NOW", &later.to_string());
    let restore = project.todo(["reactivate", "nested-lists"]).failure();
    let withdrawn = project.todo(["list", "--removed"]).success();
    project
        .todo(["show", &format!("nested-lists@{}", &id[..8])])
        .failure();

    insta::assert_snapshot!(
        "gone-after-the-window",
        redact(&format!(
            "{}---\n{}{}",
            String::from_utf8_lossy(&restore.get_output().stderr),
            String::from_utf8_lossy(&withdrawn.get_output().stderr),
            stdout(&withdrawn)
        ))
    );
    assert!(
        project.github.requests().unwrap().is_empty(),
        "todo remove, reactivate, and show must not contact GitHub"
    );
}

// spec: project/instrukt/spec/feature/work/todos UC-TD3
#[test]
fn filing_changing_preparing_and_working_on_a_todo_name_the_switch_while_tracking_is_off() {
    let project = Project::new();
    project.repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\n"
        ),
    );

    let refusals: Vec<String> = [
        vec![
            "create",
            "nested-lists",
            "Keep list depth.",
            "--kind",
            "feature",
            "--approved",
        ],
        vec![
            "update",
            "nested-lists",
            "--hold",
            "--reason",
            "waiting",
            "--needs-human",
            "true",
        ],
        vec!["work", "nested-lists"],
    ]
    .into_iter()
    .map(|args| {
        let refused = project.todo(&args).failure();
        format!(
            "todo {}\n{}",
            args[0],
            String::from_utf8_lossy(&refused.get_output().stderr)
        )
    })
    .collect();

    insta::assert_snapshot!("tracking-off", refusals.join("---\n"));
    assert!(
        !project
            .env
            .instrukt_home()
            .join("state/instrukt.db")
            .exists(),
        "nothing was recorded"
    );
}

/// `instrukt bugs <args>` run in `cwd` of the project's computer.
fn bugs(project: &Project, cwd: &std::path::Path, args: &[&str]) -> assert_cmd::assert::Assert {
    project.env.instrukt(cwd).arg("bugs").args(args).assert()
}

/// The project as this computer's publication state records it, as a sync
/// of it leaves it.
fn recorded(project: &Project) {
    let home = instrukt_core::home::Home::at_user_home(project.env.home().to_path_buf());
    let record = instrukt_core::publication::PublishedRecord {
        project: instrukt_core::ids::ProjectSlug::parse("demo").unwrap(),
        commit: instrukt_core::ids::CommitSha::parse(&project.repo.head()).unwrap(),
        checkout: project.repo.path().to_path_buf(),
        remote: None,
    };
    std::fs::create_dir_all(home.publication_state_dir()).unwrap();
    std::fs::write(
        home.publication_state_dir().join("demo.yaml"),
        serde_yaml_ng::to_string(&record).unwrap(),
    )
    .unwrap();
}

/// What a command printed on stderr, the test's directory shown as `[TMP]`.
// spec: project/instrukt/spec/feature/work/todos UC-TD9
#[test]
fn a_report_without_approval_shows_the_questions_and_files_nothing() {
    let project = Project::new();
    let shown = bugs(
        &project,
        project.repo.path(),
        &["report", "Sync drops the ops domain"],
    )
    .success();
    assert!(stdout(&shown).is_empty());
    insta::assert_snapshot!(
        "bug-report-questions",
        project.env.normalized_stderr(&shown)
    );
    insta::assert_snapshot!(project.ok(["list"]), @"no todos");
}

// spec: project/instrukt/spec/feature/work/todos UC-TD10
#[test]
fn a_faced_report_is_filed_as_a_bug_in_the_project_it_names() {
    let project = Project::new();
    // The project is one this computer records: it has published.
    recorded(&project);
    let elsewhere = project.env.home();
    let filed = bugs(
        &project,
        elsewhere,
        &[
            "report",
            "--approved",
            "Sync drops the ops domain",
            "--project",
            "demo",
            "--body",
            "`instrukt sync` in ops printed `published`; `instrukt docs index --domain ops` listed nothing.",
        ],
    )
    .success();
    let shown = project.ok(["show", "fix-sync-drops-the-ops-domain"]);
    insta::assert_snapshot!(
        "bug-report-filed",
        redact(&format!("{}---\n{shown}", stdout(&filed)))
    );

    // A project this computer does not hold: nothing is filed.
    let refused = bugs(
        &project,
        elsewhere,
        &[
            "report",
            "--approved",
            "Another defect",
            "--project",
            "elsewhere",
        ],
    )
    .failure()
    .code(1);
    insta::assert_snapshot!(project.env.normalized_stderr(&refused), @"instrukt: this computer records no project `elsewhere`; name the owning project with `--project <slug>`: this computer records demo");
    insta::assert_snapshot!(
        redact(&project.ok(["list"])),
        @"fix-sync-drops-the-ops-domain · bug · active · reflection pending"
    );
}

// spec: project/instrukt/spec/feature/work/todos UC-TD11
#[test]
fn the_open_bugs_of_a_project_are_listed_and_nothing_else() {
    let project = Project::new();
    recorded(&project);
    project.create("dark-mode", "feature", "Offer a dark mode.");
    for description in [
        "Sync drops a domain",
        "Render loses a heading",
        "Hook waits forever",
    ] {
        bugs(
            &project,
            project.repo.path(),
            &["report", "--approved", description],
        )
        .success();
    }
    project.ok(["remove", "fix-hook-waits-forever"]);
    // One bug delivered, one parked in the icebox.
    for description in ["Status hides a section", "Index skips a domain"] {
        bugs(
            &project,
            project.repo.path(),
            &["report", "--approved", description],
        )
        .success();
    }
    let head = project.repo.head();
    project.ok(["deliver", "fix-status-hides-a-section", "--commit", &head]);
    project.ok(["freeze", "fix-index-skips-a-domain"]);
    let listed = bugs(&project, project.env.home(), &["list", "--project", "demo"]).success();
    insta::assert_snapshot!(stdout(&listed), @r"
    fix-sync-drops-a-domain | active | not started
    fix-render-loses-a-heading | active | not started
    fix-index-skips-a-domain | iceboxed | not started
    ");
    // An active bug with preparation evidence stays in `preparation` until build starts,
    // then transitions to `work` via workflow-derived phase (never branch suffix heuristics).
    project.ok([
        "artifacts",
        "write",
        "fix-sync-drops-a-domain",
        "diagnosis",
        "Root cause established.",
    ]);
    project.ok(["stamp", "fix-sync-drops-a-domain", "--intent-checked"]);
    project.ok(["stamp", "fix-render-loses-a-heading", "--build-started"]);
    let phased = bugs(&project, project.env.home(), &["list", "--project", "demo"]).success();
    insta::assert_snapshot!(stdout(&phased), @r"
    fix-sync-drops-a-domain | active | preparation
    fix-render-loses-a-heading | active | work
    fix-index-skips-a-domain | iceboxed | not started
    ");
    // `--project` combines with every listing filter of the work.
    let mut filtered = Vec::new();
    for filter in ["--iceboxed", "--removed", "--delivered"] {
        let listed = project
            .env
            .instrukt(project.env.home())
            .args(["todo", "list", "--project", "demo", filter])
            .assert()
            .success();
        filtered.push(format!("{filter}: {}", redact(&stdout(&listed))));
    }
    insta::assert_snapshot!(filtered.join(""), @r"
    --iceboxed: fix-index-skips-a-domain · bug · iceboxed · reflection pending
    --removed: fix-hook-waits-forever · bug · withdrawn · reflection pending
    --delivered: fix-status-hides-a-section · bug · delivered · reflection pending
    ");
}

// spec: project/instrukt/spec/feature/work/todos UC-TD12
#[test]
fn a_bug_filed_as_ordinary_work_is_sent_to_the_front_door() {
    let project = Project::new();
    for approved in [false, true] {
        let mut args = vec![
            "create",
            "fix-render",
            "Render loses a heading.",
            "--kind",
            "bug",
        ];
        if approved {
            args.push("--approved");
        }
        let refused = project.todo(args).failure().code(1);
        insta::allow_duplicates! {
            insta::assert_snapshot!(project.env.normalized_stderr(&refused), @"instrukt: bug records are created by `instrukt bugs report '<description>'`");
        }
    }
    insta::assert_snapshot!(project.ok(["list"]), @"no todos");
}

/// Runs `instrukt <args>` in `tree` as the worker session `session`.
fn as_worker(crew: &Crew, tree: &std::path::Path, session: &str, args: &[&str]) {
    crew.project
        .env
        .instrukt(tree)
        .env("T3CODE_THREAD_ID", session.strip_prefix("t3:").unwrap())
        .args(args)
        .assert()
        .success();
}

/// The lines `todo show` prints for one role attempt, from its header to the
/// next entry.
fn attempt_record(shown: &str, attempt: &str) -> String {
    let header = format!("  {attempt}: ");
    shown
        .lines()
        .skip_while(|line| !line.starts_with(&header))
        .enumerate()
        .take_while(|(at, line)| *at == 0 || line.starts_with("    "))
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n")
}

// spec: project/instrukt/spec/feature/work/todos UC-TD13
#[test]
fn a_further_round_keeps_the_worker_that_did_the_earlier_one() {
    let mut crew = Crew::new();
    let slug = "retained-planner";
    crew.project
        .env
        .set_env("INSTRUKT_NOW", "2030-01-05T08:00:00Z");
    common::agent_profiles(
        &crew.project.env,
        "default: {candidates: [{profile: claude, model: claude-opus-5-5, effort: high}]}\n",
    );
    crew.project
        .create(slug, "change", "Keep list depth inside block quotes.");
    crew.next("prepare", slug);

    // The planner's earlier round completes and its plan is sent back.
    let first = crew.worker(slug, "planner", Some("crew/procedure/plan"));
    let session = first["session"].as_str().unwrap().to_owned();
    let tree = std::path::PathBuf::from(first["worktree"].as_str().unwrap());
    as_worker(
        &crew,
        &tree,
        &session,
        &[
            "todo",
            "artifacts",
            "write",
            slug,
            artifact_names::IMPLEMENTATION_PLAN,
            "1. Parse quotes first.",
        ],
    );
    as_worker(
        &crew,
        &tree,
        &session,
        &["todo", "stamp", slug, "--role-complete"],
    );
    crew.write(
        slug,
        artifact_names::PLAN_REVIEW_FINDINGS,
        "Nested quotes are unplanned.",
    );
    crew.stamp(slug, &["--verdict", "needs_work", "--phase", "plan_review"]);
    let earlier = attempt_record(&crew.todo(["show", slug]), "planner/1");
    assert!(!earlier.is_empty());

    // An hour later the role is given a further round, which names the
    // earlier round's conversation and is recorded on it without the runtime.
    crew.project
        .env
        .set_env("INSTRUKT_NOW", "2030-01-05T09:00:00Z");
    crew.next("prepare", slug);
    let reserved = crew
        .project
        .env
        .instrukt(crew.root())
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
            "--json",
        ])
        .write_stdin("Answer the plan review findings.")
        .assert()
        .success();
    let further: serde_json::Value = serde_json::from_slice(&reserved.get_output().stdout).unwrap();
    assert_eq!(further["prior_session"]["session"], first["session"]);
    assert_eq!(further["prior_session"]["attempt"], first["attempt"]);
    assert_eq!(further["prior_session"]["selection"], first["selection"]);
    let calls = crew.runtime.calls();
    crew.project
        .env
        .instrukt(crew.root())
        .args([
            "todo",
            "bind",
            slug,
            "--role",
            "planner",
            "--attempt",
            &further["attempt"].to_string(),
            "--session",
            &session,
            "--worktree",
            further["worktree"].as_str().unwrap(),
            "--branch",
            further["branch"].as_str().unwrap(),
            "--base",
            further["base"].as_str().unwrap(),
        ])
        .assert()
        .success();
    assert_eq!(crew.runtime.calls(), calls);

    // The further round's evidence lands on it; the earlier round's record,
    // its release time included, stays as it was.
    as_worker(
        &crew,
        &tree,
        &session,
        &[
            "todo",
            "artifacts",
            "write",
            slug,
            artifact_names::IMPLEMENTATION_PLAN,
            "1. Parse quotes first, nested quotes included.",
        ],
    );
    as_worker(
        &crew,
        &tree,
        &session,
        &["todo", "stamp", slug, "--role-complete"],
    );
    let shown = crew.todo(["show", slug]);
    assert_eq!(attempt_record(&shown, "planner/1"), earlier);
    insta::assert_snapshot!("continued-worker-record", redact(&shown));
}

// spec: project/instrukt/spec/feature/work/todos UC-TD14
#[test]
fn a_worker_bound_in_one_role_is_refused_a_binding_of_another() {
    let crew = Crew::new();
    let slug = "single-role-worker";
    crew.project
        .create(slug, "change", "Keep list depth inside block quotes.");
    crew.next("prepare", slug);

    // The planner is bound, writes its plan and completes its attempt.
    let planner = crew.worker(slug, "planner", Some("crew/procedure/plan"));
    let session = planner["session"].as_str().unwrap().to_owned();
    let tree = std::path::PathBuf::from(planner["worktree"].as_str().unwrap());
    as_worker(
        &crew,
        &tree,
        &session,
        &[
            "todo",
            "artifacts",
            "write",
            slug,
            artifact_names::IMPLEMENTATION_PLAN,
            "1. Parse quotes first.",
        ],
    );
    as_worker(
        &crew,
        &tree,
        &session,
        &["todo", "stamp", slug, "--role-complete"],
    );

    // The plan's review is reserved, and the orchestrator binds it to the
    // planner's session.
    crew.next("prepare", slug);
    let reserved = crew
        .project
        .env
        .instrukt(crew.root())
        .args([
            "todo",
            "attempt",
            slug,
            "--role",
            "plan-reviewer",
            "--procedure",
            "crew/procedure/review-plan",
            "--args",
            slug,
            "--brief",
            "-",
            "--json",
        ])
        .write_stdin("Review the plan.")
        .assert()
        .success();
    let review: serde_json::Value = serde_json::from_slice(&reserved.get_output().stdout).unwrap();
    let refused = crew
        .project
        .env
        .instrukt(crew.root())
        .args([
            "todo",
            "bind",
            slug,
            "--role",
            "plan-reviewer",
            "--attempt",
            &review["attempt"].to_string(),
            "--session",
            &session,
            "--worktree",
            review["worktree"].as_str().unwrap(),
            "--branch",
            review["branch"].as_str().unwrap(),
            "--base",
            review["base"].as_str().unwrap(),
        ])
        .assert()
        .failure();

    // The reserved review stays outstanding and unbound, and the planner's
    // session still runs its commands in the role it holds.
    let shown = crew.todo(["show", slug]);
    let outstanding = attempt_record(&shown, "plan-reviewer/1");
    assert!(!outstanding.is_empty(), "{shown}");
    let help = crew
        .project
        .env
        .instrukt(&tree)
        .env("T3CODE_THREAD_ID", session.strip_prefix("t3:").unwrap())
        .arg("--help")
        .assert()
        .success();
    let role = stdout(&help)
        .lines()
        .skip_while(|line| !line.starts_with("Role: "))
        .take_while(|line| !line.is_empty() && !line.starts_with("Usual capabilities"))
        .collect::<Vec<_>>()
        .join("\n");
    as_worker(&crew, &tree, &session, &["todo", "show", slug]);
    insta::assert_snapshot!(
        "second-role-binding-refused",
        redact(&format!(
            "{}---\n{outstanding}\n---\n{role}",
            String::from_utf8_lossy(&refused.get_output().stderr)
        ))
    );
}

#[test]
fn task_preferences_are_rejected_before_creation_or_update() {
    let project = Project::new();
    project
        .todo([
            "create",
            "pinned",
            "Run once.",
            "--kind",
            "task",
            "--agent",
            "codex",
        ])
        .failure()
        .code(2);
    project
        .todo([
            "create",
            "pinned",
            "Run once.",
            "--kind",
            "task",
            "--tier",
            "strong",
        ])
        .failure()
        .code(2);
    project.create("pinned", "task", "Run once.");
    let before = project.ok(["show", "pinned", "--json"]);
    project
        .todo(["update", "pinned", "--agent", "codex"])
        .failure()
        .code(2);
    project
        .todo(["update", "pinned", "--tier", "strong"])
        .failure()
        .code(2);
    assert_eq!(project.ok(["show", "pinned", "--json"]), before);
}

#[test]
fn a_failed_reselection_keeps_permission_to_retry_the_only_candidate() {
    let crew = Crew::new();
    let slug = "single-choice";
    crew.project
        .create(slug, "change", "Preserve reservation identity.");
    crew.next("prepare", slug);
    let tree = crew.phase_workspace(slug, true);
    let env = &crew.project.env;
    common::agent_profiles(
        env,
        "default: {candidates: [{profile: codex, model: gpt-6.1-sol, effort: medium, serviceTier: priority}]}",
    );
    let attempt = || {
        env.instrukt(&tree)
            .args(["todo", "attempt", slug, "--role", "planner", "--brief", "-"])
            .write_stdin("Plan the change.")
            .assert()
    };
    let first: serde_json::Value =
        serde_json::from_slice(&attempt().success().get_output().stdout).unwrap();
    env.run(
        &tree,
        [
            "todo",
            "attempt",
            slug,
            "--role",
            "planner",
            "--attempt",
            "1",
            "--not-started",
            "--reason",
            "Rejected before creation.",
        ],
    )
    .success();
    env.run(
        &tree,
        [
            "agents",
            "status",
            "codex",
            "unavailable",
            "--reason",
            "capacity",
        ],
    )
    .success();
    attempt().failure();
    env.run(&tree, ["agents", "status", "codex", "available"])
        .success();
    let retry: serde_json::Value =
        serde_json::from_slice(&attempt().success().get_output().stdout).unwrap();
    assert_eq!(retry, first);
    assert_eq!(retry["dispatch_allowed"].as_bool(), Some(true));
    insta::assert_json_snapshot!(retry["selection"]["options"], @r#"
    {
      "reasoningEffort": "medium",
      "serviceTier": "priority"
    }
    "#);
}

#[test]
fn updating_a_migrated_task_keeps_its_pin_as_evidence_only() {
    let p = Project::new();
    p.ok([
        "create",
        "daily",
        "Check the report.",
        "--kind",
        "task",
        "--approved",
        "--schedule",
        "cron:0 10 * * *",
    ]);
    let path = p.env.instrukt_home().join("state/instrukt.db");
    let db = instrukt_core::state_db::rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "UPDATE todos SET retired_agent='personal', retired_tier='strong' WHERE slug='daily';",
    )
    .unwrap();
    drop(db);
    p.ok(["update", "daily", "--schedule", "cron:0 12 * * *"]);
    let shown: serde_json::Value =
        serde_json::from_str(&p.ok(["show", "daily", "--json"])).unwrap();
    assert!(shown.get("agent").is_none() && shown.get("tier").is_none());
    let db = instrukt_core::state_db::rusqlite::Connection::open(path).unwrap();
    let kept:bool=db.query_row("SELECT retired_agent='personal' AND retired_tier='strong' AND schedule='cron:0 12 * * *' FROM todos WHERE slug='daily'",[],|row|row.get(0)).unwrap();
    assert!(kept);
}

#[test]
fn retired_diagnosis_settled_stamp_is_rejected_while_historical_records_load() {
    let p = Project::new();
    bugs(
        &p,
        p.repo.path(),
        &["report", "--approved", "Sync drops a domain"],
    )
    .success();
    p.ok([
        "artifacts",
        "write",
        "fix-sync-drops-a-domain",
        "diagnosis",
        "Root cause established.",
    ]);

    // `--diagnosis-settled` is retired from the CLI.
    p.env
        .instrukt(p.repo.path())
        .args([
            "todo",
            "stamp",
            "fix-sync-drops-a-domain",
            "--diagnosis-settled",
        ])
        .assert()
        .failure();

    // Historical `diagnosis_settled` stamp rows in state/instrukt.db still load cleanly.
    let shown_before: serde_json::Value =
        serde_json::from_str(&p.ok(["show", "fix-sync-drops-a-domain", "--json"])).unwrap();
    let todo_id = shown_before["record"]["id"].as_str().unwrap().to_owned();
    let diag_digest = shown_before["ledger"]["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "diagnosis")
        .unwrap()["current_digest"]
        .as_str()
        .unwrap()
        .to_owned();

    let path = p.env.instrukt_home().join("state/instrukt.db");
    let db = instrukt_core::state_db::rusqlite::Connection::open(&path).unwrap();
    let evidence = serde_json::json!({ "diagnosis": diag_digest }).to_string();
    db.execute(
        "INSERT INTO stamps (todo_id, sequence, fact, at, actor, role, model_provenance, evidence)
         VALUES (?1, 99, 'diagnosis_settled', '2026-01-01T00:00:00Z', '{\"person\":\"dev\"}', 'diagnoser', 'outside_session', ?2)",
        instrukt_core::state_db::rusqlite::params![todo_id, evidence],
    )
    .unwrap();
    db.execute(
        "UPDATE todos SET sequence = 99 WHERE id = ?1",
        instrukt_core::state_db::rusqlite::params![todo_id],
    )
    .unwrap();
    drop(db);

    let shown_json: serde_json::Value =
        serde_json::from_str(&p.ok(["show", "fix-sync-drops-a-domain", "--json"])).unwrap();
    assert!(shown_json["ledger"].get("diagnosis_settled").is_none());

    // `--diagnosis-unresolved` stays supported and places the hold.
    p.ok([
        "stamp",
        "fix-sync-drops-a-domain",
        "--diagnosis-unresolved",
        "--reason",
        "cannot reproduce",
    ]);
    let shown_after = redact(&p.ok(["show", "fix-sync-drops-a-domain"]));
    let stamp_lines: Vec<&str> = shown_after
        .lines()
        .skip_while(|line| *line != "stamps:")
        .collect();
    insta::assert_snapshot!(stamp_lines.join("\n"), @r"
    stamps:
      #99 <time> diagnosis settled — diagnosis <digest 2> — by dev as diagnoser
      #100 <time> diagnosis unresolved: cannot reproduce — diagnosis <digest 2> — by Test Developer
    ");
}
