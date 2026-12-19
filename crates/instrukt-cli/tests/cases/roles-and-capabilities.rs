#![allow(clippy::unwrap_used, reason = "isolated feature scenarios")]
use crate::common;
use crate::fixtures::documented;
use crate::fixtures::handler;
use crate::fixtures::work;
use crate::fixtures::workflow;
use common::TestEnv;

fn focused_reviewer() -> TestEnv {
    let env = TestEnv::new();
    env.run(env.home(), ["config", "init", "--global"])
        .success();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        "schema_version: 18\nrunner: {runtime: t3}\n",
    )
    .unwrap();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
        tx.execute("INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('handler','sdlc/procedure/handler','platform',1,'handler',?1,?2,'{}','t3:focused')", instrukt_core::state_db::rusqlite::params![env.home().to_string_lossy(),r#"{"role":"build-reviewer"}"#]).unwrap();
        Ok(())
    }).unwrap();
    drop(db);
    env
}

#[test]
fn focused_help_and_execution_use_the_recorded_binding() {
    let env = focused_reviewer();
    let help_and_refusal = || {
        let help = env
            .instrukt(env.home())
            .env("T3CODE_THREAD_ID", "focused")
            .args(["--help"])
            .assert()
            .success();
        let refusal = env
            .instrukt(env.home())
            .env("T3CODE_THREAD_ID", "focused")
            .args(["config", "init", "--global"])
            .assert()
            .failure();
        (
            String::from_utf8_lossy(&help.get_output().stdout).into_owned(),
            String::from_utf8_lossy(&refusal.get_output().stderr).into_owned(),
        )
    };
    // On its first turn the runner has recorded the start, and the
    // responsibility has not yet recorded the session.
    let db = state_db(&env);
    db.execute(
        "UPDATE procedure_responsibilities SET session=NULL WHERE responsibility='handler'",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO runtime_bindings(runtime,semantic_key,kind,subject,session,checkout,accepted,generation) VALUES('t3','handler','standing','handler','t3:focused',?1,0,1)",[env.home().to_str().unwrap()]).unwrap();
    let first_turn = help_and_refusal();
    db.execute(
        "UPDATE procedure_responsibilities SET session='t3:focused' WHERE responsibility='handler'",
        [],
    )
    .unwrap();
    let (help, refusal) = help_and_refusal();
    assert_eq!(first_turn, (help.clone(), refusal.clone()));
    insta::assert_snapshot!("focused-role-help", help);
    insta::assert_snapshot!("focused-role-refusal", refusal);
    // `instrukt repo submit` maps to `code-commit`, so a focused reviewer
    // neither sees it in `repo --help` nor is admitted to run it.
    let repo_help = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "focused")
        .args(["repo", "--help"])
        .assert()
        .success();
    insta::assert_snapshot!(
        "focused-role-repo-help",
        String::from_utf8_lossy(&repo_help.get_output().stdout)
    );
    let repo_submit = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "focused")
        .args(["repo", "submit"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "focused-role-repo-submit-refusal",
        String::from_utf8_lossy(&repo_submit.get_output().stderr)
    );
    // Adding a company is a machine-wide repository write outside the
    // reviewer's grants: it is refused before anything is created.
    let company = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "focused")
        .args([
            "init",
            "--company",
            "acme",
            "--name",
            "Acme",
            "--admin",
            "acme-admin",
        ])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "focused-role-company-refusal",
        String::from_utf8_lossy(&company.get_output().stderr)
    );
    assert!(!env.instrukt_home().join("companies/acme").exists());
    let before = common::Snapshot::over(Vec::new(), vec![env.instrukt_home(), env.log_dir()]);
    let read = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "focused")
        .args(["workspace", "list", "--global"])
        .assert()
        .success();
    insta::assert_snapshot!(
        "focused-workspace-read",
        String::from_utf8_lossy(&read.get_output().stdout)
    );
    let refused = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "focused")
        .args([
            "workspace",
            "init",
            "design",
            "--project",
            "demo",
            "--title",
            "Design",
            "--summary",
            "Prepare the design",
        ])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "focused-workspace-write-refused",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
    assert!(
        before
            .changed_excluding_activity(&env.instrukt_home())
            .is_empty(),
        "workspace admission changed {:?}",
        before.changed_excluding_activity(&env.instrukt_home())
    );
    // A machine-wide installation read outside the reviewer's grants is
    // refused before any project layer is read, so a project layer that
    // cannot be read never admits it.
    std::fs::write(
        env.instrukt_home().join("agents.yaml"),
        instrukt_core::config::SHIPPED_AGENTS
            .replace("    - {action: installation-read, scope: any}\n", ""),
    )
    .unwrap();
    let broken = env.git_repo("broken");
    broken.write("instrukt.yaml", "schema_version: [\n");
    let fleet = env
        .instrukt(broken.path())
        .env("T3CODE_THREAD_ID", "focused")
        .args(["fleet", "members"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "focused-role-installation-read-refusal",
        String::from_utf8_lossy(&fleet.get_output().stderr)
    );
}

// spec: project/instrukt/spec/feature/configuration/roles-and-capabilities UC-RCAP6
#[test]
fn focused_mcp_ownership_follows_recorded_home() {
    let env = focused_reviewer();
    let mut agents: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(instrukt_core::config::SHIPPED_AGENTS).unwrap();
    agents["roles"]["build-reviewer"]["can"] =
        serde_yaml_ng::from_str("[{action: mcp-access, scope: own}]").unwrap();
    std::fs::write(
        env.instrukt_home().join("agents.yaml"),
        serde_yaml_ng::to_string(&agents).unwrap(),
    )
    .unwrap();
    state_db(&env).execute(
        "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session)
         SELECT 'project-handler',procedure,'project:demo',generation,'project-handler',checkout,declaration,request,'t3:project-handler'
         FROM procedure_responsibilities WHERE responsibility='handler'", []
    ).unwrap();
    let list = |thread: &str, selectors: &[&str]| {
        env.instrukt(env.home())
            .env("T3CODE_THREAD_ID", thread)
            .arg("mcp")
            .args(selectors)
            .args(["list", "--json"])
            .assert()
    };
    list("focused", &[]).success();
    let selected = list("focused", &["--company", "absent"]).failure();
    let project = list("project-handler", &[]).failure();
    assert_eq!(selected.get_output().stderr, project.get_output().stderr);
    insta::assert_snapshot!(String::from_utf8_lossy(&project.get_output().stderr),
        @"instrukt: role `build-reviewer` (focused) cannot perform mcp-access on mcp list with its own scope; return the required action to the dispatcher in your own output or assigned artifact");
}

// spec: project/instrukt/spec/feature/configuration/roles-and-capabilities UC-RCAP1
#[test]
fn a_delegated_builder_can_inspect_and_record_its_work_without_releasing_anothers_claim() {
    let crew = workflow::Crew::new();
    crew.project
        .create("parser", "change", "Improve parser depth.");
    let assignment = crew.worker("parser", "builder", Some("crew/procedure/build"));
    let session = assignment["session"]
        .as_str()
        .unwrap()
        .strip_prefix("t3:")
        .unwrap();
    let workspace = std::path::Path::new(assignment["worktree"].as_str().unwrap());
    let run = |args: &[&str]| {
        crew.project
            .env
            .instrukt(workspace)
            .env("T3CODE_THREAD_ID", session)
            .args(args)
            .assert()
    };
    let help = run(&["todo", "--help"]).success();
    insta::assert_snapshot!(
        "delegated-builder-todo-help",
        String::from_utf8_lossy(&help.get_output().stdout)
    );
    let help = run(&["todo", "artifacts", "write", "--help"]).success();
    let leaf_help = String::from_utf8_lossy(&help.get_output().stdout);
    let lines: Vec<_> = leaf_help.lines().map(str::trim_end).collect();
    insta::assert_snapshot!("delegated-builder-write-help", lines.join("\n"));
    run(&[
        "todo",
        "artifacts",
        "write",
        "parser",
        "build-findings",
        "Build evidence.",
    ])
    .success();
    insta::assert_snapshot!(crew.todo(["artifacts", "read", "parser", "build-findings"]), @"Build evidence.");
    let before = crew.todo(["show", "parser", "--json"]);
    let refused = run(&[
        "todo", "attempt", "parser", "--role", "verifier", "--brief", "Verify.",
    ])
    .failure();
    let capability_refusal = String::from_utf8_lossy(&refused.get_output().stderr).into_owned();
    assert_eq!(crew.todo(["show", "parser", "--json"]), before);
    let refused = run(&["todo", "update", "parser", "--unclaim"]).failure();
    let claim_refusal = String::from_utf8_lossy(&refused.get_output().stderr);
    insta::assert_snapshot!(
        "delegated-builder-refusals",
        work::redact(&format!("{capability_refusal}---\n{claim_refusal}"))
    );
    assert_eq!(crew.todo(["show", "parser", "--json"]), before);
}

#[test]
fn a_bound_reviewer_can_write_its_own_evidence_but_cannot_choose_another_assignment() {
    let crew = workflow::Crew::new();
    crew.project
        .create("parser", "change", "Improve parser depth.");
    let assignment = crew.worker(
        "parser",
        "plan-reviewer",
        Some("crew/procedure/review-plan"),
    );
    let session = assignment["session"]
        .as_str()
        .unwrap()
        .strip_prefix("t3:")
        .unwrap();
    let workspace = std::path::Path::new(assignment["worktree"].as_str().unwrap());
    crew.project
        .env
        .instrukt(workspace)
        .env("T3CODE_THREAD_ID", session)
        .args([
            "todo",
            "artifacts",
            "write",
            "parser",
            "plan-review-findings",
            "Review completed.",
        ])
        .assert()
        .success();
    let before = crew.todo(["show", "parser", "--json"]);
    // Supplying a target role never widens the caller's recorded reviewer grant.
    let refused = crew
        .project
        .env
        .instrukt(workspace)
        .env("T3CODE_THREAD_ID", session)
        .args([
            "todo", "attempt", "parser", "--role", "builder", "--brief", "-",
        ])
        .write_stdin("Build it.")
        .assert()
        .failure();
    insta::assert_snapshot!(
        "target-role-does-not-widen-caller",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
    assert_eq!(crew.todo(["show", "parser", "--json"]), before);
    crew.project.create("other", "change", "Separate work.");
    let before = crew.todo(["show", "other", "--json"]);
    let refused = crew
        .project
        .env
        .instrukt(workspace)
        .env("T3CODE_THREAD_ID", session)
        .args([
            "todo",
            "artifacts",
            "write",
            "other",
            "plan-review-findings",
            "Wrong target.",
        ])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "other-todo-refused",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
    assert_eq!(crew.todo(["show", "other", "--json"]), before);
}

#[test]
fn verifier_can_record_evidence_but_not_commit_or_render_docs() {
    // The shipped `verifier`, with no local agents entry, is a focused
    // reviewer: its own evidence and stamp, never a commit or a docs write.
    let crew = workflow::Crew::new();
    crew.project
        .create("verified", "change", "Verify parser depth.");
    let verifier = crew.worker("verified", "verifier", Some("crew/procedure/verify"));
    let verifier_session = verifier["session"]
        .as_str()
        .unwrap()
        .strip_prefix("t3:")
        .unwrap()
        .to_owned();
    let verifier_workspace = std::path::PathBuf::from(verifier["worktree"].as_str().unwrap());
    let run = |args: &[&str]| {
        crew.project
            .env
            .instrukt(&verifier_workspace)
            .env("T3CODE_THREAD_ID", &verifier_session)
            .args(args)
            .assert()
    };
    run(&[
        "todo",
        "artifacts",
        "write",
        "verified",
        "verification-findings",
        "Tier 0: no live surface changed.",
    ])
    .success();
    run(&["todo", "stamp", "verified", "--verification", "tier_0_skip"]).success();
    let head = crew
        .project
        .env
        .git(&verifier_workspace, ["rev-parse", "HEAD"]);
    std::fs::write(
        verifier_workspace.join("probe.txt"),
        "not the verifier's to commit",
    )
    .unwrap();
    crew.project
        .env
        .git(&verifier_workspace, ["add", "probe.txt"]);
    let commit = run(&["repo", "commit", "-m", "chore: verifier commit"]).failure();
    let render = run(&["docs", "render"]).failure();
    assert_eq!(
        crew.project
            .env
            .git(&verifier_workspace, ["rev-parse", "HEAD"]),
        head
    );
    insta::assert_snapshot!(
        "verifier-commit-refusal",
        String::from_utf8_lossy(&commit.get_output().stderr)
    );
    insta::assert_snapshot!(
        "verifier-docs-write-refusal",
        String::from_utf8_lossy(&render.get_output().stderr)
    );
}

#[test]
fn directly_addressed_denied_help_uses_the_reporting_path_without_exposing_forms() {
    let env = focused_reviewer();
    let output = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "focused")
        .args(["config", "init", "--help"])
        .assert()
        .success();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.get_output().stdout), @"role `build-reviewer` (focused) cannot perform config-write on config init with its ungranted scope; return the required action to the dispatcher in your own output or assigned artifact");
}

// spec: project/instrukt/spec/feature/configuration/roles-and-capabilities UC-RCAP2
#[test]
fn activated_responsibilities_apply_implicit_default_and_configured_roles_with_todos_off() {
    let mut h = handler::Handler::activate(None, |_| {});
    let home = instrukt_core::home::Home::at_user_home(h.computer.env.home().to_path_buf());
    let index = instrukt_core::index::GlobalIndex::load(&home)
        .unwrap()
        .unwrap();
    let published = index
        .snippets
        .iter()
        .find(|entry| entry.id.as_str() == "reactions/procedure/respond")
        .unwrap();
    assert_eq!(published.role.as_deref(), Some("event-handler"));
    insta::assert_snapshot!("activated-event-handler", h.help());
    h.call(&["events", "list"]).assert().success();
    h.call(&["config", "init", "--global"]).assert().success();

    h.activate_next("custom", "custom-handler", |agents| {
        agents["default"]["class"] = "focused".into();
        agents["default"]["can"] = serde_yaml_ng::from_str("[read]").unwrap();
    });
    h.call(&["events", "list"]).assert().success();
    let denied = h.call(&["config", "init", "--global"]).assert().failure();
    insta::assert_snapshot!(
        "inherited-unknown-handler-scope",
        String::from_utf8_lossy(&denied.get_output().stderr)
    );
    insta::assert_snapshot!("inherited-unknown-handler-assignment", h.help());

    h.activate_next("focused", "focused-handler", |agents| {
        agents["roles"]["focused-handler"] =
            serde_yaml_ng::from_str("{class: focused, can: [read]}").unwrap();
    });
    h.call(&["events", "list"]).assert().success();
    let denied = h.call(&["config", "init", "--global"]).assert().failure();
    insta::assert_snapshot!(
        "activated-focused-handler-refusal",
        String::from_utf8_lossy(&denied.get_output().stderr)
    );
}

// Scope admission needs the recorded assignment and the target home, not an
// event delivery or a native launch. The CLI still resolves both from the
// disposable project's published procedure and state database.
struct StandingScope {
    computer: crate::fixtures::event_transport::Computer,
    runtime: crate::fixtures::t3::FakeT3,
}
impl StandingScope {
    fn new() -> Self {
        let computer = crate::fixtures::event_transport::Computer::without_upstream(&[(
            "docs/domain/reactions/procedure/respond.md",
            documented::snippet(
                "procedure",
                "Respond",
                "Answer a fact.",
                "role: focused-handler\nsubscription_home: project\nsubscriptions: [example.changed]\n",
                &[],
                "Inspect the current fact.\n",
            ),
        )]);
        let env = &computer.env;
        let runtime = crate::fixtures::t3::FakeT3::create(env);
        std::fs::write(
            env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3}}\n",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let mut agents: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(instrukt_core::config::SHIPPED_AGENTS).unwrap();
        agents["roles"]["focused-handler"] = serde_yaml_ng::from_str(
            "{class: focused, can: [read, {action: standing-bind, scope: own}]}",
        )
        .unwrap();
        std::fs::write(
            env.instrukt_home().join("agents.yaml"),
            serde_yaml_ng::to_string(&agents).unwrap(),
        )
        .unwrap();
        let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
            "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('scope-test','reactions/procedure/respond','project:fork',1,'scope-test',?1,?2,'{}','t3:focused')",
            instrukt_core::state_db::rusqlite::params![computer.project.path().to_str().unwrap(), r#"{"role":"focused-handler"}"#],
        ).unwrap();
            Ok(())
        }).unwrap();
        Self { computer, runtime }
    }

    fn other(&self) -> common::Repo {
        let other = documented::project(&self.computer.env, "other", &[]);
        documented::sync(&self.computer.env, &other);
        other
    }

    fn call(&self, args: &[&str]) -> assert_cmd::Command {
        let mut command = self.computer.env.instrukt(self.computer.project.path());
        command.env("T3CODE_THREAD_ID", "focused").args(args);
        command
    }

    fn foreign_reservation(&self) -> (common::Repo, serde_json::Value) {
        let other = self.other();
        // An unrelated, unassigned caller reserves its own project's entry.
        let reserved = self
            .computer
            .env
            .instrukt(other.path())
            .env("T3CODE_THREAD_ID", "operator")
            .args(["events", "bind", "reactions/procedure/respond", "--reserve"])
            .assert()
            .success();
        (
            other,
            serde_json::from_slice(&reserved.get_output().stdout).unwrap(),
        )
    }
}

#[test]
fn standing_bind_own_never_reserves_another_project_home() {
    let h = StandingScope::new();
    let other = h.other();
    let before: i64 = h
        .computer
        .db()
        .query_row(
            "SELECT count(*) FROM manual_standing_reservations",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let denied = h
        .computer
        .env
        .instrukt(other.path())
        .env("T3CODE_THREAD_ID", "focused")
        .args(["events", "bind", "reactions/procedure/respond", "--reserve"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "foreign-standing-reservation",
        String::from_utf8_lossy(&denied.get_output().stderr)
    );
    let after: i64 = h
        .computer
        .db()
        .query_row(
            "SELECT count(*) FROM manual_standing_reservations",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(before, after);
}

#[test]
fn standing_bind_own_does_not_bind_a_foreign_home_reservation_from_its_own_cwd() {
    let h = StandingScope::new();
    let (other, reserved) = h.foreign_reservation();
    let evidence = serde_json::json!({"session":"t3:foreign-native","title":reserved["key"],"assignment":reserved["brief"]});
    h.runtime.seed(
        "foreign-native",
        other.path(),
        reserved["key"].as_str().unwrap(),
        reserved["brief"].as_str().unwrap(),
    );
    let denied = h
        .call(&[
            "events",
            "bind",
            "reactions/procedure/respond",
            "--reservation",
            reserved["reservation"].as_str().unwrap(),
            "--session",
            "t3:foreign-native",
            "--evidence",
            "-",
        ])
        .write_stdin(evidence.to_string())
        .assert()
        .failure();
    insta::assert_snapshot!(
        "foreign-standing-binding",
        String::from_utf8_lossy(&denied.get_output().stderr)
    );
    let bound: Option<String> = h
        .computer
        .db()
        .query_row(
            "SELECT session FROM manual_standing_reservations WHERE token=?1",
            [reserved["reservation"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(bound.is_none());
}

#[test]
fn standing_bind_own_does_not_resolve_a_foreign_home_start_from_its_own_cwd() {
    let h = StandingScope::new();
    let (_other, reserved) = h.foreign_reservation();
    let denied = h
        .call(&[
            "events",
            "bind",
            "reactions/procedure/respond",
            "--reservation",
            reserved["reservation"].as_str().unwrap(),
            "--not-started",
            "--reason",
            "The native start did not occur.",
        ])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "foreign-standing-no-start",
        String::from_utf8_lossy(&denied.get_output().stderr)
    );
    let retry: bool = h
        .computer
        .db()
        .query_row(
            "SELECT retry_allowed FROM manual_standing_reservations WHERE token=?1",
            [reserved["reservation"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!retry);
}

fn inherited_builder(agents: &mut serde_yaml_ng::Value) {
    agents["roles"]["builder"]
        .as_mapping_mut()
        .unwrap()
        .remove("class");
    agents["roles"]["builder"]
        .as_mapping_mut()
        .unwrap()
        .remove("can");
    agents["roles"]["builder"]["candidates"] =
        serde_yaml_ng::from_str("[{profile: codex, model: gpt-6-luna, effort: high}]").unwrap();
}
fn native_selection(h: &handler::Handler, name: &str) {
    let shown = h
        .computer
        .env
        .run(h.computer.project.path(), ["sessions", "list", "--json"])
        .success();
    insta::assert_json_snapshot!(
        name,
        serde_json::from_str::<serde_json::Value>(&work::redact(&String::from_utf8_lossy(
            &shown.get_output().stdout,
        )))
        .unwrap()
    );
}

#[test]
fn activation_preserves_inherited_builder_model_choices_and_edited_file() {
    let h = handler::Handler::activate(Some("builder"), |agents| {
        inherited_builder(agents);
        agents.as_mapping_mut().unwrap().remove("bundles");
    });
    native_selection(&h, "inherited-known-handler-selection");
    assert_eq!(
        std::fs::read(h.computer.env.instrukt_home().join("agents.yaml")).unwrap(),
        h.agents_before
    );
}

/// A company's agent: a standing session of the `company-agent` role.
fn company_agent() -> TestEnv {
    let env = TestEnv::new();
    env.run(env.home(), ["config", "init", "--global"])
        .success();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
        tx.execute("INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('assistance','company/procedure/assistance','platform',1,'assistance',?1,?2,'{}','t3:company')", instrukt_core::state_db::rusqlite::params![env.home().to_string_lossy(),r#"{"role":"company-agent"}"#]).unwrap();
        Ok(())
    }).unwrap();
    drop(db);
    env
}

// spec: project/instrukt/spec/feature/configuration/roles-and-capabilities UC-RCAP3
#[test]
fn a_company_agent_may_report_defects_and_change_no_other_work() {
    let env = company_agent();
    let help = |args: &[&str]| {
        let output = env
            .instrukt(env.home())
            .env("T3CODE_THREAD_ID", "company")
            .args(args)
            .assert()
            .success();
        String::from_utf8_lossy(&output.get_output().stdout).into_owned()
    };
    // Its help names what it may do: reading the record and reporting a
    // defect into any project, and no other work-record write.
    insta::assert_snapshot!("company-agent-help", help(&["--help"]));

    // A standing company-assigned conversation session is admitted to living
    // workspaces (and other commands outside focused-role/object/external gates)
    // without a company-session refusal (`project/instrukt/policy/standing-agent-freedom`).
    {
        let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role) VALUES ('acme','slack','C1','conv-acme','t3:company-conv','company-agent')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }
    let workspace_list = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "company-conv")
        .args(["workspace", "list", "--global"])
        .assert()
        .success();
    insta::assert_snapshot!(
        String::from_utf8_lossy(&workspace_list.get_output().stdout),
        @"
    scope: global
    tags:
      (none)
    workspaces:
      (none)
    "
    );

    // `instrukt company status` is admitted under `company-reply:own` for
    // `company-agent` (passing capability admission and reaching the
    // conversation-session check) and refused by capability admission for a
    // role lacking `company-reply` (such as `builder`).
    let status_admitted = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "company")
        .args(["company", "status", "--text", "Checking records..."])
        .assert()
        .failure();
    let status_admitted_err = String::from_utf8_lossy(&status_admitted.get_output().stderr);
    {
        let db = state_db(&env);
        db.execute(
            "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session)
             VALUES ('builder-resp','sdlc/procedure/lifecycle/work/build','platform',1,'builder-key',?1,?2,'{}','t3:builder-sess')",
            instrukt_core::state_db::rusqlite::params![
                env.home().to_string_lossy(),
                r#"{"role":"builder"}"#,
            ],
        )
        .unwrap();
    }
    let status_denied = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "builder-sess")
        .args(["company", "status", "--text", "Unauthorized update"])
        .assert()
        .failure();
    let status_denied_err = String::from_utf8_lossy(&status_denied.get_output().stderr);
    insta::assert_snapshot!(
        "company-status-admission",
        format!(
            "{}\n{}",
            status_admitted_err.trim(),
            status_denied_err.trim()
        )
    );

    // `instrukt company members`, `instrukt company channels`, `instrukt company message`,
    // `instrukt company scheduled list`, and `instrukt company scheduled cancel` follow the
    // same `company-reply:own` capability boundary: admitted for `company-agent`
    // (reaching the conversation-binding check) and refused by capability admission for
    // `builder`.
    let mut outreach_admission = Vec::new();
    for (label, args) in [
        ("members", vec!["company", "members"]),
        ("channels", vec!["company", "channels"]),
        (
            "message",
            vec![
                "company",
                "message",
                "--to",
                "anna@example.com",
                "--text",
                "Hello",
            ],
        ),
        ("scheduled-list", vec!["company", "scheduled", "list"]),
        (
            "scheduled-cancel",
            vec!["company", "scheduled", "cancel", "--id", "Q1001"],
        ),
    ] {
        let admitted = env
            .instrukt(env.home())
            .env("T3CODE_THREAD_ID", "company")
            .args(&args)
            .assert()
            .failure();
        let admitted_err = String::from_utf8_lossy(&admitted.get_output().stderr);
        let denied = env
            .instrukt(env.home())
            .env("T3CODE_THREAD_ID", "builder-sess")
            .args(&args)
            .assert()
            .failure();
        let denied_err = String::from_utf8_lossy(&denied.get_output().stderr);
        outreach_admission.push(format!(
            "[{label}:company-agent]\n{}\n[{label}:builder]\n{}",
            admitted_err.trim(),
            denied_err.trim()
        ));
    }
    insta::assert_snapshot!("company-outreach-admission", outreach_admission.join("\n"));

    // An agents.yaml edited before `report` existed keeps working: its
    // company agent holds what that file gives it, and no `bug-report`.
    let file = env.instrukt_home().join("agents.yaml");
    let edited = instrukt_core::config::SHIPPED_AGENTS
        .replace(
            "can: [read, tools, report, {action: feedback-submit, scope: any}]",
            "can: [read, tools, {action: feedback-submit, scope: any}]",
        )
        .replace("  report:\n    - {action: bug-report, scope: any}\n", "")
        .replace("    - {action: bug-report, scope: own}\n", "")
        .replace("    - {action: bug-report, scope: any}\n", "");
    std::fs::write(&file, edited).unwrap();
    let without = help(&["--help"]);
    insta::assert_snapshot!(
        without.lines().skip_while(|line| !line.starts_with("Role:")).collect::<Vec<_>>().join("\n"),
        @"
    Role: company-agent · class: standing. Scope comes from assignment assistance. Object claims, phase
    and writer constraints apply.
    Usual capabilities: role: company-agent; class: standing; grants: docs-read:any, workspace-read:any,
    todo-read:any, artifact-read:any, agents-read:any, config-read:any, repository-read:any,
    code-check:any, eval-read:any, events-read:any, installation-read:any, mcp-access:own,
    company-reply:own, safety-check:any, feedback-submit:any
    "
    );
}

// spec: project/instrukt/spec/feature/configuration/roles-and-capabilities UC-RCAP5
#[test]
fn on_a_home_left_behind_the_upgrade_boundary_admits_its_caller_by_its_own_grants() {
    use instrukt_core::state_db::rusqlite::{Connection, params};
    let env = TestEnv::new();
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    let global = env.instrukt_home().join("instrukt.yaml");
    let older = "schema_version: 8\nrunner: {runtime: t3}\n";
    std::fs::write(&global, older).unwrap();
    let db_file = env.instrukt_home().join("state/instrukt.db");
    {
        let db = Connection::open(&db_file).unwrap();
        db.execute_batch(include_str!(
            "../../../instrukt-core/src/state_db/schema-v45.sql"
        ))
        .unwrap();
        db.pragma_update(None, "user_version", 45).unwrap();
        for (key, home, role, session) in [
            ("author", "platform", "knowledge-author", "t3:author"),
            ("assessor", "platform", "config-assessor", "t3:assessor"),
        ] {
            db.execute(
                "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES (?1,'sdlc/procedure/handler',?2,1,?1,?3,?4,'{}',?5)",
                params![key, home, env.home().to_string_lossy(), format!(r#"{{"role":"{role}"}}"#), session],
            )
            .unwrap();
        }
    }
    let run = |session: &str, args: &[&str]| {
        env.instrukt(env.home())
            .env("T3CODE_THREAD_ID", session)
            .args(args)
            .output()
            .unwrap()
    };
    let as_found = || {
        let version: u32 = Connection::open(&db_file)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        (std::fs::read_to_string(&global).unwrap(), version)
    };
    let backups = env.instrukt_home().join("backups");
    let shown =
        |bytes: &[u8]| String::from_utf8_lossy(bytes).replace(global.to_str().unwrap(), "[GLOBAL]");

    // A focused agent without installation-write is refused by its grants;
    // nothing is backed up or migrated, and no door to install is named.
    let refused = run("author", &["install", "--module", "conversations"]);
    assert!(!refused.status.success());
    insta::assert_snapshot!(shown(&refused.stderr), @"instrukt: role `knowledge-author` (focused) cannot perform installation-write on install with its ungranted scope; return the required action to the dispatcher in your own output or assigned artifact");
    assert_eq!(as_found(), (older.to_owned(), 45));
    assert!(!backups.exists());

    // Its help and its validation are what its own role permits.
    let agents = env.instrukt_home().join("agents.yaml");
    let previous = "schema_version: 4\nroles: {knowledge-author: {order: [codex]}}";
    std::fs::write(&agents, previous).unwrap();
    let help_behind = run("author", &["--help"]);
    assert!(help_behind.status.success());
    let validated = run("author", &["config", "validate", "--global"]);
    assert!(validated.status.success());
    assert_eq!(std::fs::read_to_string(&agents).unwrap(), previous);
    insta::assert_snapshot!(shown(&validated.stderr).replace(agents.to_str().unwrap(),"[AGENTS]"), @"
    instrukt: [AGENTS]: schema_version 4 inspected as 5; instrukt install converts it
    instrukt: [GLOBAL]: schema_version 8 inspected as 18; `instrukt install` converts it
    ");

    // A focused agent holding installation-write is admitted.
    let admitted = run("assessor", &["install", "--module", "conversations"]);
    assert!(
        admitted.status.success(),
        "{}",
        String::from_utf8_lossy(&admitted.stderr)
    );

    // The help it got on the home left behind is the help it gets on the
    // current home.
    let help_current = run("author", &["--help"]);
    assert_eq!(help_behind.stdout, help_current.stdout);
}

/// The state database of `env`'s instrukt home, opened directly.
fn state_db(env: &TestEnv) -> instrukt_core::state_db::rusqlite::Connection {
    instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap()
}

/// A project policy with every required section, whose rule is `rule`.
fn policy(title: &str, rule: &str) -> String {
    format!(
        "---\ndescription: The {title} policy.\n---\n\n# {title} — Policy\n\n## Rules\n\n{rule}\n\n\
         ## Rationale\n\nBecause.\n\n## Scope\n\nAll work.\n\n## Enforcement\n\nReview.\n\n\
         ## Exceptions\n\nNone.\n"
    )
}

// spec: project/instrukt/spec/feature/configuration/roles-and-capabilities UC-RCAP4
#[test]
fn a_focused_authors_hook_runs_are_admitted_in_its_own_workspace() {
    let mut crew = workflow::Crew::new();
    // The hook sections call `instrukt` by name, as an installed one would.
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_instrukt"))
        .parent()
        .unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        crew.project.env.injected("PATH").unwrap()
    );
    crew.project.env.set_env("PATH", &path);
    crew.project
        .env
        .instrukt(crew.root())
        .args(["hooks", "install"])
        .assert()
        .success();
    crew.project
        .create("guidance", "change", "Select the house policy.");
    let builder = crew.worker("guidance", "builder", Some("crew/procedure/build"));
    let session = builder["session"]
        .as_str()
        .unwrap()
        .strip_prefix("t3:")
        .unwrap();
    let workspace = std::path::Path::new(builder["worktree"].as_str().unwrap());
    std::fs::create_dir_all(workspace.join("docs/project/policy")).unwrap();
    std::fs::write(
        workspace.join("docs/project/policy/house.md"),
        policy("House", "Be kind."),
    )
    .unwrap();
    std::fs::write(
        workspace.join("docs/project/index.yaml"),
        "compression: off\nexpanded:\n  - project/demo/policy/house\n",
    )
    .unwrap();
    let env = &crew.project.env;
    env.git(
        workspace,
        [
            "add",
            "docs/project/policy/house.md",
            "docs/project/index.yaml",
        ],
    );
    env.instrukt(workspace)
        .env("T3CODE_THREAD_ID", session)
        .args([
            "repo",
            "commit",
            "--review",
            "--todo",
            "guidance",
            "--message",
            "Select the house policy\n\nThe project's agents follow it.",
        ])
        .assert()
        .success();
    insta::assert_snapshot!(
        "focused-author-committed-rendering",
        env.git(workspace, ["show", "HEAD:AGENTS.md"])
    );
    let base = env.path("").display().to_string();
    let head = env.git(workspace, ["rev-parse", "HEAD"]);
    let status = env
        .instrukt(workspace)
        .env("T3CODE_THREAD_ID", session)
        .args(["hooks", "status"])
        .assert()
        .success();
    insta::assert_snapshot!(
        "focused-author-hooks-status",
        String::from_utf8_lossy(&status.get_output().stdout)
            .replace(base.trim_end_matches('/'), "[TMP]")
            .replace(&head, "[SHA]")
    );

    // Outside its worktree, in the primary checkout, the same run is refused
    // before it runs: a staged selection change would otherwise have the
    // rendered `AGENTS.md` staged beside it.
    let root = crew.root();
    std::fs::create_dir_all(root.join("docs/project/policy")).unwrap();
    std::fs::write(
        root.join("docs/project/policy/house.md"),
        policy("House", "Be kind."),
    )
    .unwrap();
    std::fs::write(
        root.join("docs/project/index.yaml"),
        "compression: off\nexpanded:\n  - project/demo/policy/house\n",
    )
    .unwrap();
    env.git(root, ["add", "docs/project"]);
    let refused = env
        .instrukt(root)
        .env("T3CODE_THREAD_ID", session)
        .args(["hooks", "run", "pre-commit"])
        .assert()
        .failure();
    insta::assert_snapshot!(String::from_utf8_lossy(&refused.get_output().stderr), @"instrukt: role `builder` (focused) cannot perform code-commit on hooks run with its own scope; return the required action to the dispatcher in your own output or assigned artifact");
    insta::assert_snapshot!(env.git(root, ["status", "--porcelain"]), @r"
    A  docs/project/index.yaml
    A  docs/project/policy/house.md
    ");
}

#[test]
fn company_list_admits_company_sessions_and_requires_config_read_any_for_focused_roles() {
    let env = focused_reviewer();
    let home_str = env.instrukt_home().display().to_string();

    // Seed two valid companies so an admitted caller observes real output.
    for name in ["northwind", "acme"] {
        let dir = env.instrukt_home().join("companies").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("company.yaml"),
            format!(
                "schema_version: {}\ncompany: {name}\n",
                instrukt_core::config::COMPANY_SCHEMA_VERSION
            ),
        )
        .unwrap();
    }

    // Record a company-bound conversation session (`company-agent`, `standing` class).
    {
        let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role) VALUES ('acme','slack','C1','conv-acme','t3:company-conv','company-agent')",
                [],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    // A standing company-bound conversation session is admitted to `instrukt company list`
    // without modifying home or logs (`project/instrukt/policy/standing-agent-freedom`).
    let before_company =
        common::Snapshot::over(Vec::new(), vec![env.instrukt_home(), env.log_dir()]);
    let company_ok = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "company-conv")
        .args(["company", "list"])
        .assert()
        .success();
    let changed = before_company.changed_excluding_sqlite_read_sidecars();
    assert!(
        changed.is_empty(),
        "company-session list changed {changed:?}"
    );
    insta::assert_snapshot!(
        String::from_utf8_lossy(&company_ok.get_output().stdout)
            .replace(&home_str, "[INSTRUKT_HOME]"),
        @"
    acme	[INSTRUKT_HOME]/companies/acme
    northwind	[INSTRUKT_HOME]/companies/northwind
    "
    );

    // A focused role holding `config-read: any` without a company assignment succeeds.
    let before_admitted =
        common::Snapshot::over(Vec::new(), vec![env.instrukt_home(), env.log_dir()]);
    let focused_ok = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "focused")
        .args(["company", "list"])
        .assert()
        .success();
    let changed = before_admitted.changed_excluding_sqlite_read_sidecars();
    assert!(
        changed.is_empty(),
        "focused company list changed {changed:?}"
    );
    insta::assert_snapshot!(
        String::from_utf8_lossy(&focused_ok.get_output().stdout)
            .replace(&home_str, "[INSTRUKT_HOME]"),
        @"
    acme	[INSTRUKT_HOME]/companies/acme
    northwind	[INSTRUKT_HOME]/companies/northwind
    "
    );

    // Removing `config-read: any` from the focused role refuses `instrukt company list`.
    std::fs::write(
        env.instrukt_home().join("agents.yaml"),
        instrukt_core::config::SHIPPED_AGENTS
            .replace("    - {action: config-read, scope: any}\n", ""),
    )
    .unwrap();
    let before_denied =
        common::Snapshot::over(Vec::new(), vec![env.instrukt_home(), env.log_dir()]);
    let focused_denied = env
        .instrukt(env.home())
        .env("T3CODE_THREAD_ID", "focused")
        .args(["company", "list"])
        .assert()
        .failure();
    let changed = before_denied.changed_excluding_sqlite_read_sidecars();
    assert!(changed.is_empty(), "focused refusal changed {changed:?}");
    insta::assert_snapshot!(
        "company-list-focused-refusal",
        String::from_utf8_lossy(&focused_denied.get_output().stderr)
    );
}

#[test]
fn workspace_record_admits_company_sessions_and_requires_workspace_write_for_focused_roles() {
    let env = TestEnv::new();
    let repo = documented::project(&env, "demo", &[]);
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: demo\ngithub: {{repository: fixture/demo}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    documented::sync(&env, &repo);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.run(
        repo.path(),
        [
            "workspace",
            "init",
            "notes",
            "--title",
            "Notes",
            "--summary",
            "Workspace for capability checks",
        ],
    )
    .success();

    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    {
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role) VALUES ('acme','slack','C1','conv-acme','t3:company-ws-rec','company-agent')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('rev-ws','sdlc/procedure/handler','project:demo',1,'rev-ws',?1,?2,'{}','t3:rev-ws-rec')",
                instrukt_core::state_db::rusqlite::params![repo.path().to_string_lossy(), r#"{"role":"build-reviewer"}"#],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('bld-ws','sdlc/procedure/handler','project:demo',1,'bld-ws',?1,?2,'{}','t3:bld-ws-rec')",
                instrukt_core::state_db::rusqlite::params![repo.path().to_string_lossy(), r#"{"role":"builder"}"#],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }

    // Standing company session is admitted to `workspace record` without a
    // company-session refusal (`project/instrukt/policy/standing-agent-freedom`).
    env.instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "company-ws-rec")
        .args(["workspace", "record", "notes", "--note", "index.md"])
        .assert()
        .success();

    // A focused role with `workspace-read` only (`build-reviewer`) is refused `workspace record`,
    // while `builder` (`workspace-write: own`) is admitted in its own project.
    let reviewer_refused = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "rev-ws-rec")
        .args(["workspace", "record", "notes", "--note", "index.md"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "workspace-record-reviewer-refusal",
        String::from_utf8_lossy(&reviewer_refused.get_output().stderr)
    );

    env.instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "bld-ws-rec")
        .args(["workspace", "record", "notes", "--note", "index.md"])
        .assert()
        .success();

    // Verify typed governed-action outcome codes persisted to activity.db.
    let snap = instrukt_todos::activity::ActivityStore::read_all(&home).unwrap();
    let company_row = snap
        .governed_actions
        .iter()
        .find(|row| row.session_id.as_deref() == Some("t3:company-ws-rec"))
        .expect("governed action recorded for standing company session");
    assert_eq!(
        company_row.outcome,
        instrukt_todos::activity::ActionOutcome::Completed
    );
    assert_eq!(company_row.code, None);
    let reviewer_code = snap
        .governed_actions
        .iter()
        .find(|row| row.session_id.as_deref() == Some("t3:rev-ws-rec"))
        .and_then(|row| row.code);
    assert_eq!(
        reviewer_code,
        Some(instrukt_todos::activity::OutcomeCode::RoleScopeRefused)
    );
}

fn setup_feedback_role_env() -> (TestEnv, common::Repo) {
    let env = TestEnv::new();
    let repo = documented::project(&env, "demo", &[]);
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: demo\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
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
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    {
        let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role) VALUES ('acme','slack','C1','conv-fb','t3:company-fb','company-agent')",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('stand-fb','sdlc/procedure/handler','project:demo',1,'stand-fb',?1,?2,'{}','t3:standing-fb')",
                instrukt_core::state_db::rusqlite::params![repo.path().to_string_lossy(), r#"{"role":"integrator"}"#],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('build-fb','sdlc/procedure/handler','project:demo',1,'build-fb',?1,?2,'{}','t3:builder-fb')",
                instrukt_core::state_db::rusqlite::params![repo.path().to_string_lossy(), r#"{"role":"builder"}"#],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    }
    (env, repo)
}

#[test]
fn default_can_find_feedback() {
    let (env, repo) = setup_feedback_role_env();
    let sub = env.run(repo.path(), ["feedback", "--help"]).success();
    insta::assert_snapshot!(
        "feedback_help",
        String::from_utf8_lossy(&sub.get_output().stdout)
    );
}

#[test]
fn standing_can_submit_feedback() {
    let (env, repo) = setup_feedback_role_env();
    let standing_help = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "standing-fb")
        .args(["feedback", "--help"])
        .assert()
        .success();
    insta::assert_snapshot!(
        String::from_utf8_lossy(&standing_help.get_output().stdout),
        @"
    Submit one generalized, plain-text product feedback observation to the machine's configured
    collector (off by default)

    Usage: instrukt feedback --text <TEXT>

    Options:
          --text <TEXT>  Generalized plain-text observation to submit (non-blank)
      -h, --help         Print help
      -V, --version      Print version

    Action: feedback-submit · scope: any. Object claims, phase and writer constraints apply.
    "
    );

    // Admitted past role checks; reaches disabled-by-default door rather than RoleScopeRefused.
    env.instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "standing-fb")
        .args(["feedback", "--text", "standing gap note"])
        .assert()
        .failure();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let snap = instrukt_todos::activity::ActivityStore::read_all(&home).unwrap();
    let row = snap
        .governed_actions
        .iter()
        .find(|row| row.action == instrukt_todos::activity::GovernedAction::Feedback)
        .expect("feedback attempt recorded in activity.db");
    assert_eq!(row.outcome, instrukt_todos::activity::ActionOutcome::Failed);
    assert_ne!(
        row.code,
        Some(instrukt_todos::activity::OutcomeCode::RoleScopeRefused)
    );
}

#[test]
fn company_agent_can_submit_feedback() {
    let (env, repo) = setup_feedback_role_env();
    env.instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "company-fb")
        .args(["feedback", "--text", "company assistant note"])
        .assert()
        .failure();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let snap = instrukt_todos::activity::ActivityStore::read_all(&home).unwrap();
    let row = snap
        .governed_actions
        .iter()
        .find(|row| row.action == instrukt_todos::activity::GovernedAction::Feedback)
        .expect("feedback attempt recorded in activity.db");
    assert_eq!(row.outcome, instrukt_todos::activity::ActionOutcome::Failed);
    assert_ne!(
        row.code,
        Some(instrukt_todos::activity::OutcomeCode::RoleScopeRefused)
    );
}

#[test]
fn builder_cannot_submit_feedback() {
    let (env, repo) = setup_feedback_role_env();
    // Hidden in role-aware help for focused builder: requesting `feedback --help` emits refusal.
    let help = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "builder-fb")
        .args(["feedback", "--help"])
        .assert()
        .success();
    insta::assert_snapshot!(
        String::from_utf8_lossy(&help.get_output().stdout),
        @"role `builder` (focused) cannot perform feedback-submit on feedback with its ungranted scope; return the required action to the dispatcher in your own output or assigned artifact"
    );

    // Refused at admission before any sender config/network step, even when destination is configured.
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nfeedback:\n  destination: upstream\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    env.instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "builder-fb")
        .args(["feedback", "--text", "untrusted repo observation"])
        .assert()
        .failure();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let snap = instrukt_todos::activity::ActivityStore::read_all(&home).unwrap();
    let row = snap
        .governed_actions
        .iter()
        .find(|row| row.action == instrukt_todos::activity::GovernedAction::Feedback)
        .expect("refused feedback attempt recorded in activity.db");
    assert_eq!(row.subject, None);
    assert_eq!(
        row.code,
        Some(instrukt_todos::activity::OutcomeCode::RoleScopeRefused)
    );
}

fn insert_feedback_binding(
    env: &crate::common::TestEnv,
    session_id: &str,
    digest_char: char,
    accepted: i64,
    checkout_override: Option<&std::path::Path>,
) {
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let platform_dir = checkout_override
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| home.platform_dir());
    std::fs::create_dir_all(&platform_dir).unwrap();
    let db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    let key = format!("instrukt:feedback:{}", digest_char.to_string().repeat(64));
    db.conn()
        .execute(
            "INSERT INTO runtime_bindings(runtime,semantic_key,kind,project,subject,session,display_title,checkout,accepted,generation)
             VALUES('t3',?1,'feedback',NULL,?1,?2,'Product feedback digest',?3,?4,1)",
            instrukt_core::state_db::rusqlite::params![
                key,
                format!("t3:{session_id}"),
                platform_dir.to_string_lossy(),
                accepted,
            ],
        )
        .unwrap();
}

#[test]
fn curator_is_focused_before_acceptance() {
    let (env, repo) = setup_feedback_role_env();
    insert_feedback_binding(&env, "curator-pre", 'a', 0, None);

    // Pre-acceptance feedback binding already resolves as focused feedback-curator:
    // docs-read works, while ungranted config-write and feedback-submit are refused.
    env.instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "curator-pre")
        .args(["docs", "index"])
        .assert()
        .success();

    let denied_config = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "curator-pre")
        .args(["config", "init", "--global"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "curator_denied_config",
        String::from_utf8_lossy(&denied_config.get_output().stderr)
    );

    env.instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "curator-pre")
        .args(["feedback", "--text", "curator cannot re-submit"])
        .assert()
        .failure();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let snap = instrukt_todos::activity::ActivityStore::read_all(&home).unwrap();
    let row = snap
        .governed_actions
        .iter()
        .find(|row| row.action == instrukt_todos::activity::GovernedAction::Feedback)
        .expect("refused feedback attempt recorded in activity.db");
    assert_eq!(
        row.code,
        Some(instrukt_todos::activity::OutcomeCode::RoleScopeRefused)
    );
}

#[test]
fn conflicting_curator_identity_is_refused() {
    let (env, repo) = setup_feedback_role_env();
    // Same native session carries both an existing standing/company assignment (`company-fb`)
    // and a feedback curator binding -> must refuse as conflicting identity.
    insert_feedback_binding(&env, "company-fb", 'b', 1, None);
    let refused = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "company-fb")
        .args(["docs", "index"])
        .assert()
        .failure();
    let normalized = String::from_utf8_lossy(&refused.get_output().stderr).replace(
        &env.instrukt_home().display().to_string(),
        "<instrukt-home>",
    );
    insta::assert_snapshot!("conflicting_curator_identity", normalized);
}

#[test]
fn feedback_binding_outside_platform_home_is_refused() {
    let (env, repo) = setup_feedback_role_env();
    insert_feedback_binding(&env, "curator-bad-checkout", 'c', 1, Some(repo.path()));
    let bad = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "curator-bad-checkout")
        .args(["docs", "index"])
        .assert()
        .failure();
    let normalized = String::from_utf8_lossy(&bad.get_output().stderr)
        .replace(
            &env.instrukt_home().display().to_string(),
            "<instrukt-home>",
        )
        .replace(&repo.path().display().to_string(), "<repo-checkout>");
    insta::assert_snapshot!("curator_bad_checkout", normalized);
}

#[test]
fn unbound_caller_cannot_alert_for_digest() {
    let (env, repo) = setup_feedback_role_env();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner:\n  runtime: t3\n  notify: \"true\"\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    insert_feedback_binding(&env, "curator-real", 'd', 1, None);

    let res = env
        .instrukt(repo.path())
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "digest_alert_unbound_refused",
        String::from_utf8_lossy(&res.get_output().stderr)
    );

    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    let count: i64 = db
        .conn()
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn wrong_session_cannot_alert_for_digest() {
    let (env, repo) = setup_feedback_role_env();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner:\n  runtime: t3\n  notify: \"true\"\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    insert_feedback_binding(&env, "curator-real", 'd', 1, None);

    let unassigned = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "unassigned-session")
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "digest_alert_wrong_session_refused",
        String::from_utf8_lossy(&unassigned.get_output().stderr)
    );

    let company = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "company-fb")
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .failure();
    assert_eq!(
        String::from_utf8_lossy(&company.get_output().stderr),
        String::from_utf8_lossy(&unassigned.get_output().stderr)
    );

    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    let count: i64 = db
        .conn()
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn curator_cannot_forward_free_text() {
    let (env, repo) = setup_feedback_role_env();
    // Even if `feedback-curator` inherits a broad bundle (including `operator-alert` with `any` scope)
    // while remaining `class: focused`, it must still be refused the free-form `--episode`/`--summary`
    // alert path, and the refused `--episode` operand must never enter `state/activity.db`.
    std::fs::write(
        env.instrukt_home().join("agents.yaml"),
        "schema_version: 5\nroles:\n  feedback-curator:\n    class: focused\n    can:\n      - read\n      - {action: operator-alert, scope: any}\n",
    )
    .unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner:\n  runtime: t3\n  notify: \"true\"\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    insert_feedback_binding(&env, "curator-free-text", 'e', 1, None);

    let secret_episode = "untrusted-exfil-episode-99";
    let secret_summary = "untrusted exfil summary text";
    let refused = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "curator-free-text")
        .args([
            "events",
            "alert",
            "--episode",
            secret_episode,
            "--summary",
            secret_summary,
        ])
        .assert()
        .failure();
    assert_eq!(
        String::from_utf8_lossy(&refused.get_output().stderr).trim(),
        format!(
            "instrukt: {}",
            instrukt_runner::standing::FOCUSED_CURATOR_ALERT_REFUSAL
        )
    );

    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    let event_count: i64 = db
        .conn()
        .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(event_count, 0, "refused free-form alert must emit no event");

    let snap = instrukt_todos::activity::ActivityStore::read_all(&home).unwrap();
    let row = snap
        .governed_actions
        .iter()
        .find(|row| row.action == instrukt_todos::activity::GovernedAction::EventsAlert)
        .unwrap();
    assert_eq!(
        row.subject, None,
        "refused curator `--episode` operand must be discarded before activity recording"
    );
    assert_eq!(
        row.code,
        Some(instrukt_todos::activity::OutcomeCode::RoleScopeRefused)
    );
    assert!(
        snap.governed_actions
            .iter()
            .all(|entry| entry.subject.as_deref() != Some(secret_episode)),
        "no activity row may retain the refused curator operand"
    );
}
