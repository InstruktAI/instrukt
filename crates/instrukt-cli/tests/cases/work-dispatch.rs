//! `project/instrukt/spec/feature/runner/work-dispatch`: a wake-up
//! dispatches eligible work into the procedure declaring its lane's
//! orchestrator role when the project chose automatic pickup, and leaves
//! it for a deliberate start otherwise; with both the todos and events
//! modules off, the runner's commands refuse and name both switches.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::common;
use crate::fixtures::flavor;
use crate::fixtures::runtime;
use crate::fixtures::work;
use common::TestEnv;
use flavor::Tracked;
use runtime::FakeRuntime;

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn with_automatic_pickup_eligible_work_is_dispatched_to_an_agent() {
    let project = Tracked::new(true);
    project.todo([
        "create",
        "tidy-imports",
        "Sort the imports of every module.",
        "--kind",
        "change",
        "--approved",
    ]);

    project.tick();

    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    insta::assert_snapshot!("dispatched-opening", project.rt.opening("s1"));
    insta::assert_snapshot!(
        "dispatched-record",
        work::redact(&project.todo(["show", "tidy-imports"]))
    );

    // Once the developer chooses deliberate pickup, eligible work awaits
    // their start.
    project.repo.write(
        "instrukt.yaml",
        &project
            .repo
            .read("instrukt.yaml")
            .replace("autostart: {enabled: true}", "autostart: {enabled: false}"),
    );
    project.todo([
        "create",
        "sort-tests",
        "Sort the tests of every module.",
        "--kind",
        "change",
        "--approved",
    ]);
    let sent = project.rt.sent_count("s1");

    project.tick();

    // Neither started nor delivered into the running session.
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(
        project.rt.sent_count("s1"),
        sent,
        "{:?}",
        project.rt.calls()
    );
}

fn create_change(project: &Tracked) {
    project.todo([
        "create",
        "tidy-imports",
        "Sort the imports of every module.",
        "--kind",
        "change",
        "--approved",
    ]);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn a_project_choosing_automatic_pickup_in_its_own_layer_is_dispatched_by_the_machines_wake_up() {
    // Work tracking is project-scoped (`modules.todos: true`); the machine's
    // wake-up dispatches it.
    let project = Tracked::new(true);
    create_change(&project);

    project.tick();

    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD3
#[test]
fn todos_are_picked_up_when_a_projects_event_responses_are_not_admitted() {
    // The machine configures `runner.runtime` without `nats:`, so runner event
    // responses are withheld (`EventsNeedTransport`) while todos remain admitted.
    let project = Tracked::without_nats(true);
    create_change(&project);

    project.tick();

    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    // The computer's status names runner event responses as not admitted,
    // with the setting they need.
    let out = project
        .env
        .run(project.env.home(), ["events", "status", "--json"])
        .success();
    let status: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let admission = serde_json::to_string_pretty(&status["admission"])
        .unwrap()
        .replace(&project.repo.path().display().to_string(), "[REPO]")
        .replace(&project.env.instrukt_home().display().to_string(), "[HOME]");
    insta::assert_snapshot!("events-not-admitted-in-status", admission);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn work_claimed_while_github_is_unreachable_is_dispatched_at_once() {
    let mut project = Tracked::new(true);
    create_change(&project);

    project.github.stop();
    project.tick();
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());

    project.github.resume();
    project.tick();
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    insta::assert_snapshot!(
        "dispatched-while-github-unreachable",
        work::redact(&project.todo(["show", "tidy-imports"]))
    );
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD2
#[test]
fn with_work_tracking_and_event_responses_off_the_runner_refuses_and_names_both() {
    let mut env = TestEnv::new();
    let rt = FakeRuntime::new(&env, "rt", false);
    let global = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(global.parent().unwrap()).unwrap();
    std::fs::write(
        &global,
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let repo = env.git_repo("demo");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: demo\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    repo.commit("the developer's project");
    for args in [vec!["tick"], vec!["run"], vec!["sessions", "list"]] {
        let refused = env.run(repo.path(), &args).failure();
        insta::assert_snapshot!(
            format!("refused-{}", args[0]),
            String::from_utf8_lossy(&refused.get_output().stderr)
        );
    }
    assert!(rt.calls().is_empty(), "{:?}", rt.calls());

    // A company declaring a connector: the runner runs with work tracking
    // and event responses off (given global local NATS transport); a tick
    // still serves only those two and keeps refusing.
    let _nats = crate::common::nats::NatsServer::new();
    let slack = crate::fixtures::slack::FakeSlack::start();
    env.set_env("INSTRUKT_SLACK_API_URL", &slack.api_url);
    let _source = crate::fixtures::history::T3Store::create(&env);
    let nats_decl = _nats.declaration(&env, None);
    let global_cfg = env.instrukt_home().join("instrukt.yaml");
    std::fs::write(
        &global_cfg,
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n{nats_decl}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    crate::fixtures::conversing::company_home(
        &env,
        "acme",
        crate::fixtures::slack::APP_TOKEN,
        crate::fixtures::slack::BOT_TOKEN,
        &crate::fixtures::conversing::slack_settings("{}", ""),
    );
    crate::fixtures::conversing::publish_company_procedure(&env);
    let refused = env.run(repo.path(), ["tick"]).failure();
    insta::assert_snapshot!(
        "refused-tick",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
    let _runner = crate::fixtures::conversing::Running::spawn(
        env.instrukt_process(repo.path())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );
    crate::fixtures::conversing::wait("the runner's connector connection", || {
        slack.connections() > 0
    });
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD2
#[test]
fn whether_run_has_a_company_to_serve_is_what_admission_decides() {
    let mut env = TestEnv::new();
    let _nats = crate::common::nats::NatsServer::new();
    let nats_decl = _nats.declaration(&env, None);
    let slack = crate::fixtures::slack::FakeSlack::start();
    env.set_env("INSTRUKT_SLACK_API_URL", &slack.api_url);
    let _source = crate::fixtures::history::T3Store::create(&env);
    // Every module and runner runtime is off: only a company's connector gives
    // `instrukt run` something to serve.
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n{nats_decl}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    crate::fixtures::conversing::company_home(
        &env,
        "acme",
        crate::fixtures::slack::APP_TOKEN,
        crate::fixtures::slack::BOT_TOKEN,
        &crate::fixtures::conversing::slack_settings("{}", ""),
    );
    crate::fixtures::conversing::publish_company_procedure(&env);
    // Whether it has one is what the runner's admission decides for the
    // same files. A machine layer admission refuses is the command's error,
    // named, as the runner refuses to start on it, even where a module is on
    // that would otherwise let the command go on: `instrukt sessions`, which
    // asks admission only for this, says so.
    let machine = env.instrukt_home().join("instrukt.yaml");
    let valid_machine = std::fs::read_to_string(&machine).unwrap();
    std::fs::write(
        &machine,
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nllm:\n  screening:\n    url: http://127.0.0.1:1/v1\n    model: test-screener\nbogus: 1\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let refused = env.run(env.home(), ["sessions", "list"]).failure().code(1);
    insta::assert_snapshot!(
        "unadmitted-run",
        String::from_utf8_lossy(&refused.get_output().stderr)
            .replace(&env.home().display().to_string(), "[HOME]")
    );
    std::fs::write(&machine, valid_machine).unwrap();
    // A company document admission refuses leaves that company out: there is
    // nothing to serve, as the runner would host nothing.
    let document = env.instrukt_home().join("companies/acme/company.yaml");
    let valid = std::fs::read_to_string(&document).unwrap();
    std::fs::write(&document, format!("{valid}bogus: 1\n")).unwrap();
    let refused = env.run(env.home(), ["run"]).failure();
    insta::assert_snapshot!(
        "refused-run",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
    // Admitted, the company is served: the runner connects its connector.
    std::fs::write(&document, valid).unwrap();
    let _runner = crate::fixtures::conversing::Running::spawn(
        env.instrukt_process(env.home())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );
    crate::fixtures::conversing::wait("the runner's connector connection", || {
        slack.connections() > 0
    });
}

fn selection_config(project: &Tracked, settings: &str) {
    common::agent_profiles(&project.env, settings);
}
fn chosen(project: &Tracked) -> String {
    let result = project
        .env
        .run(project.repo.path(), ["sessions", "list", "--all", "--json"])
        .success();
    work::redact(
        &String::from_utf8(result.get_output().stdout.clone())
            .unwrap()
            .replace(
                project.env.path("").to_str().unwrap().trim_end_matches('/'),
                "[TMP]",
            ),
    )
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn sequential_selection_exhausts_the_first_family_chain_before_trying_another_family() {
    let p = Tracked::new(true);
    selection_config(
        &p,
        "default: {order: [claude, codex], tier: strong}\nprofiles:\n  claude:\n    strong: [{model: claude-sonnet-5-5, effort: high}, {model: claude-opus-5-5, effort: high}]\n",
    );
    p.env
        .run(
            p.repo.path(),
            [
                "agents",
                "status",
                "claude",
                "unavailable",
                "--model",
                "claude-sonnet-5-5",
                "--until",
                "2099-01-01T00:00:00Z",
                "--reason",
                "quota",
            ],
        )
        .success();
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    insta::assert_snapshot!("sequential-family-chain", chosen(&p));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn exhausted_family_capacity_falls_back_to_the_next_family() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    p.env
        .run(
            p.repo.path(),
            [
                "agents",
                "status",
                "claude",
                "unavailable",
                "--reason",
                "capacity",
            ],
        )
        .success();
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    insta::assert_snapshot!("next-family-selection", chosen(&p));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn an_expired_model_mark_lapses_before_dispatch() {
    let mut p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    p.env.set_env("INSTRUKT_NOW", "2030-01-01T00:00:00Z");
    p.env
        .run(
            p.repo.path(),
            [
                "agents",
                "status",
                "claude",
                "unavailable",
                "--model",
                "claude-opus-5-5",
                "--until",
                "2030-01-02T00:00:00Z",
                "--reason",
                "quota",
            ],
        )
        .success();
    p.env.set_env("INSTRUKT_NOW", "2030-01-02T00:00:00Z");
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    insta::assert_snapshot!("expired-model-selection", chosen(&p));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn a_task_preference_and_tier_override_the_procedure_and_global_preferences() {
    let mut p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude], tier: light}\n");
    p.authorized_task(
        "selected-task",
        "2030-01-06T09:00:00Z",
        &["--agent", "antigravity", "--tier", "strong"],
    );
    p.tick_at("2030-01-06T09:00:01Z");
    assert_eq!(p.rt.started_count(), 1);
    insta::assert_snapshot!("task-selection-precedence", chosen(&p));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn runner_start_passes_the_resolved_provider_and_model_as_cli_arguments() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude], tier: standard}\n");
    create_change(&p);
    p.tick();
    let command =
        p.rt.calls()
            .into_iter()
            .find(|line| line.starts_with("thread start "))
            .unwrap();
    insta::assert_snapshot!(
        "explicit-native-start-arguments",
        work::redact(&command.replace(
            p.env.path("").to_str().unwrap().trim_end_matches('/'),
            "[TMP]"
        ))
    );
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL1
#[test]
fn a_global_tier_override_replaces_that_chain_and_retains_other_shipped_tiers() {
    let p = Tracked::new(false);
    selection_config(
        &p,
        "profiles:\n  codex:\n    light: [{model: gpt-6.1-sol, effort: xhigh}]\n",
    );
    p.env
        .run(p.repo.path(), ["config", "validate", "--global"])
        .success();
    let result = p
        .env
        .run(p.repo.path(), ["config", "show", "agents"])
        .success();
    insta::assert_snapshot!(
        "chain-entry-override",
        serde_json::to_string_pretty(&serde_json::from_slice::<serde_json::Value>(&result.get_output().stdout).unwrap()["profiles"]["codex"]).unwrap()
    );
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn the_procedure_role_selects_its_configured_profile_order_and_tier() {
    let p = Tracked::new(true);
    selection_config(
        &p,
        "default: {order: [claude], tier: light}\nroles: {todo-orchestrator: {class: agent, can: [read, worker, record, orchestrate], order: [antigravity], tier: strong}}\n",
    );
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    insta::assert_snapshot!("procedure-selection-precedence", chosen(&p));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn capacity_returning_after_total_exhaustion_starts_without_a_phantom_pending_request() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [codex], tier: strong}\n");
    p.env
        .run(
            p.repo.path(),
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
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 0);
    p.env
        .run(p.repo.path(), ["agents", "status", "codex", "available"])
        .success();
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    insta::assert_snapshot!("capacity-returned-selection", chosen(&p));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS13
#[test]
fn a_captured_native_start_retries_the_same_selection_without_an_operator() {
    let p = Tracked::new(true);
    selection_config(
        &p,
        "default: {order: [codex, claude], tier: strong}\nprofiles:\n  codex:\n    strong: [{model: gpt-6.2-astra, effort: high}, {model: gpt-6.1-sol, effort: high}]\n",
    );
    let fake = runtime::FakeT3::create(&p.env);
    fake.flag("start-failure", true);
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 0);
    p.env
        .run(
            p.repo.path(),
            [
                "agents",
                "status",
                "codex",
                "unavailable",
                "--model",
                "gpt-6.2-astra",
                "--until",
                "2099-01-01T00:00:00Z",
                "--reason",
                "quota",
            ],
        )
        .success();
    fake.flag("start-failure", false);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    assert_eq!(fake.provider("s1").as_str(), "codex");
    let sessions: serde_json::Value = serde_json::from_str(&chosen(&p)).unwrap();
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    insta::assert_json_snapshot!(sessions[0]["model"], @r#""gpt-6.2-astra""#);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn an_unready_profile_is_skipped_before_any_thread_is_created() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == "claudeAgent" {
                provider["installed"] = false.into();
            }
        }
    });
    create_change(&p);
    p.tick();
    let threads: serde_json::Value = serde_json::from_str(&chosen(&p)).unwrap();
    assert_eq!(threads.as_array().unwrap().len(), 1);
    insta::assert_json_snapshot!("ready-profile-fallback", threads[0]["provider"]);
    assert!(p.env.path("t3-readiness/request.json").exists());
    assert!(
        p.rt.calls()
            .iter()
            .any(|line| line.starts_with("auth session revoke "))
    );
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn a_full_usage_window_marks_that_profiles_models_with_expiry() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == "claudeAgent" {
                provider["usageLimits"] = serde_json::json!({"checkedAt":"2030-01-01T00:00:00Z","windows":[{"id":"weekly","kind":"weekly","label":"Weekly","usedPercent":100,"resetsAt":"2099-01-01T00:00:00Z"}]});
            }
        }
    });
    create_change(&p);
    p.tick();
    let marks = p
        .env
        .run(p.repo.path(), ["agents", "availability"])
        .success();
    let marks: serde_json::Value = serde_json::from_slice(&marks.get_output().stdout).unwrap();
    assert!(!marks.as_array().unwrap().is_empty());
    insta::assert_json_snapshot!("snapshot-quota-marks", marks);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn a_full_window_scoped_to_one_model_marks_only_that_models_family() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    // Fable's seven-day window is full; the session window for every model
    // is not.
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == "claudeAgent" {
                provider["usageLimits"] = serde_json::json!({"checkedAt":"2030-01-01T00:00:00Z","windows":[
                    {"id":"five_hour","kind":"session","label":"Session","usedPercent":40,"resetsAt":"2099-01-01T00:00:00Z"},
                    {"id":"seven_day_fable","kind":"weekly","label":"Weekly · Fable","usedPercent":100,"resetsAt":"2099-01-01T00:00:00Z"}
                ]});
            }
        }
    });
    create_change(&p);
    p.tick();
    let marks = p
        .env
        .run(p.repo.path(), ["agents", "availability"])
        .success();
    let marks: serde_json::Value = serde_json::from_slice(&marks.get_output().stdout).unwrap();
    // Only Fable's model is unavailable: claude-opus-5-5, claude-sonnet-5-5
    // and claude-haiku-5-5 carry no mark.
    insta::assert_json_snapshot!(marks, @r#"
    [
      {
        "profile": "claude",
        "model": "claude-fable-5-2",
        "status": "unavailable",
        "until": "2099-01-01T00:00:00Z",
        "reason": "quota: window seven_day_fable at 100%"
      }
    ]
    "#);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn automatic_quota_marks_follow_the_latest_snapshot() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    let windows = |windows: serde_json::Value| {
        common::t3_readiness::update(&p.env, |snapshot| {
            for provider in snapshot["providers"].as_array_mut().unwrap() {
                if provider["instanceId"] == "claudeAgent" {
                    provider["usageLimits"] =
                        serde_json::json!({"checkedAt":"2030-01-01T00:00:00Z","windows":windows});
                }
            }
        });
    };
    let marks = || {
        let out = p
            .env
            .run(p.repo.path(), ["agents", "availability"])
            .success();
        serde_json::from_slice::<serde_json::Value>(&out.get_output().stdout).unwrap()
    };
    // A snapshot marks every model of the profile.
    windows(serde_json::json!([
        {"id":"weekly","kind":"weekly","label":"Weekly","usedPercent":100,"resetsAt":"2099-01-01T00:00:00Z"}
    ]));
    create_change(&p);
    p.tick();
    assert_eq!(marks().as_array().unwrap().len(), 4);
    // The operator restricts one of them by hand meanwhile.
    p.env
        .run(
            p.repo.path(),
            [
                "agents",
                "status",
                "claude",
                "unavailable",
                "--model",
                "claude-opus-5-5",
                "--until",
                "2099-01-01T00:00:00Z",
                "--reason",
                "operator restriction",
            ],
        )
        .success();
    // The next snapshot has only Fable's window full: only Fable keeps its
    // automatic mark, and the manual restriction stays as set.
    windows(serde_json::json!([
        {"id":"weekly","kind":"weekly","label":"Weekly","usedPercent":40,"resetsAt":"2099-01-01T00:00:00Z"},
        {"id":"seven_day_fable","kind":"weekly","label":"Weekly · Fable","usedPercent":100,"resetsAt":"2099-01-01T00:00:00Z"}
    ]));
    p.tick();
    insta::assert_json_snapshot!("quota-marks-follow-the-snapshot", marks());
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn compatible_protocol_and_shape_admit_different_release_diagnostics() {
    let p = Tracked::new(true);
    let file = common::t3_readiness::state_file(&p.env);
    let mut state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    state["serverVersion"] = "99.0.0".into();
    std::fs::write(file, state.to_string()).unwrap();
    std::fs::write(p.env.path("t3-state/release"), "t3 v99.0.0-compatible").unwrap();
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    assert!(
        p.rt.calls()
            .iter()
            .any(|line| line.starts_with("thread start "))
    );
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn unreported_models_fall_through_the_same_ready_profiles_chain() {
    let p = Tracked::new(true);
    selection_config(
        &p,
        "default: {order: [claude, codex], tier: strong}\nprofiles:\n  claude:\n    strong: [{model: not-reported, effort: high}, {model: claude-opus-5-5, effort: high}]\n",
    );
    create_change(&p);
    p.tick();
    let threads: serde_json::Value = serde_json::from_str(&chosen(&p)).unwrap();
    assert_eq!(threads.as_array().unwrap().len(), 1);
    insta::assert_json_snapshot!("reported-chain-fallback", threads[0]["model"]);
    let calls =
        p.rt.calls()
            .into_iter()
            .filter(|line| line.starts_with("auth ") || line == "--version")
            .collect::<Vec<_>>();
    insta::assert_json_snapshot!("readiness-command-contract", calls);
    let request: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(p.env.path("t3-readiness/request.json")).unwrap(),
    )
    .unwrap();
    insta::assert_json_snapshot!("readiness-rpc-envelope", request);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn native_auto_selection_does_not_require_a_reported_model_slug() {
    let p = Tracked::new(true);
    selection_config(
        &p,
        "default: {order: [claude], tier: strong}\nprofiles:\n  claude:\n    strong: [{model: auto, effort: high}]\n",
    );
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == "claudeAgent" {
                provider["models"] = serde_json::json!([]);
            }
        }
    });
    create_change(&p);
    p.tick();
    let threads: serde_json::Value = serde_json::from_str(&chosen(&p)).unwrap();
    assert_eq!(threads.as_array().unwrap().len(), 1);
    insta::assert_json_snapshot!("native-auto-model", threads[0]["model"]);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn quota_without_a_reset_records_one_hour_and_preserves_a_manual_restriction() {
    let mut p = Tracked::new(true);
    p.env.set_env("INSTRUKT_NOW", "2030-01-01T00:00:00Z");
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    p.env
        .run(
            p.repo.path(),
            [
                "agents",
                "status",
                "claude",
                "unavailable",
                "--model",
                "claude-opus-5-5",
                "--until",
                "2099-01-01T00:00:00Z",
                "--reason",
                "operator restriction",
            ],
        )
        .success();
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == "claudeAgent" {
                provider["usageLimits"] = serde_json::json!({"checkedAt":"2030-01-01T00:00:00Z","windows":[{"id":"session","kind":"session","label":"Session","usedPercent":100}]});
            }
        }
    });
    create_change(&p);
    p.tick();
    let marks = p
        .env
        .run(p.repo.path(), ["agents", "availability"])
        .success();
    let marks: serde_json::Value = serde_json::from_slice(&marks.get_output().stdout).unwrap();
    assert_eq!(marks.as_array().unwrap().len(), 5);
    insta::assert_json_snapshot!("quota-default-and-manual", marks);
}

/// Whether `instrukt events status` shows the readiness refresh failing.
fn readiness_failing(p: &Tracked) -> bool {
    let out = p
        .env
        .run(p.env.home(), ["events", "status", "--json"])
        .success();
    let status: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    status["workers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["worker"] == "readiness")
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn malformed_readiness_is_a_failed_refresh_the_start_proceeds_and_its_token_is_revoked() {
    let p = Tracked::new(true);
    std::fs::write(p.env.path("t3-readiness/malformed"), "").unwrap();
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    // The tick's readiness ended with it: no worker is shown.
    assert!(!readiness_failing(&p));
    assert!(
        p.rt.calls()
            .iter()
            .any(|line| line.starts_with("auth session revoke "))
    );
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn a_failed_readiness_token_revocation_is_logged_and_the_start_proceeds() {
    let p = Tracked::new(true);
    runtime::FakeT3::create(&p.env).flag("revoke-failure", true);
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    assert!(!readiness_failing(&p));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn an_incomplete_claude_authentication_probe_skips_its_bundled_models() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == "claudeAgent" {
                provider["status"] = "warning".into();
                provider["auth"]["status"] = "unknown".into();
            }
        }
    });
    create_change(&p);
    p.tick();
    let threads: serde_json::Value = serde_json::from_str(&chosen(&p)).unwrap();
    insta::assert_json_snapshot!("incomplete-claude-probe-fallback", threads[0]["provider"]);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn a_successfully_probed_codex_custom_configuration_needs_no_openai_login() {
    let p = Tracked::new(true);
    selection_config(&p, "default: {order: [codex], tier: strong}\n");
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == "codex" {
                provider["status"] = "ready".into();
                provider["auth"]["status"] = "unknown".into();
            }
        }
    });
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn compatible_readiness_releases_do_not_block_start() {
    let p = Tracked::new(true);
    let file = common::t3_readiness::state_file(&p.env);
    let mut state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    state["serverVersion"] = "future-compatible".into();
    std::fs::write(file, state.to_string()).unwrap();
    runtime::FakeT3::create(&p.env).release("future-cli");
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn an_unknown_native_descriptor_keeps_start_pending_until_supported() {
    let p = Tracked::new(true);
    let file = common::t3_readiness::state_file(&p.env);
    let mut state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    state["version"] = 2.into();
    std::fs::write(&file, state.to_string()).unwrap();
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 0);
    state["version"] = 1.into();
    std::fs::write(&file, state.to_string()).unwrap();
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    // The tick's readiness ended with it: no worker is shown.
    assert!(!readiness_failing(&p));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD1
#[test]
fn a_reused_snapshot_never_renews_a_lapsed_quota_restriction() {
    let mut p = Tracked::new(true);
    selection_config(&p, "default: {order: [claude, codex], tier: strong}\n");
    // The operator's clock, replaced whole at each move.
    let clock = p.env.path("clock");
    let mut now: jiff::Timestamp = "2030-01-01T00:00:00Z".parse().unwrap();
    let set_clock = |at: jiff::Timestamp| {
        let next = clock.with_extension("next");
        std::fs::write(&next, at.to_string()).unwrap();
        std::fs::rename(&next, &clock).unwrap();
    };
    set_clock(now);
    p.env
        .set_env("INSTRUKT_NOW", &format!("@{}", clock.display()));
    let agents =
        instrukt_core::config::Agents::parse(instrukt_core::config::SHIPPED_AGENTS).unwrap();
    let profile =
        |name: &str| &agents.profiles[&instrukt_core::ids::ProfileName::parse(name).unwrap()];
    // A manual restriction on a model of another profile stays as set.
    let manual = profile("antigravity").strong[0]["model"]
        .as_str()
        .unwrap()
        .to_owned();
    p.env
        .run(
            p.repo.path(),
            [
                "agents",
                "status",
                "antigravity",
                "unavailable",
                "--model",
                &manual,
                "--until",
                "2099-01-01T00:00:00Z",
                "--reason",
                "operator restriction",
            ],
        )
        .success();
    // At t=0 the snapshot reports the first profile's window full, with no
    // reset given.
    let claude = profile("claude").instance.clone();
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == claude.as_str() {
                provider["usageLimits"] = serde_json::json!({"checkedAt":"2030-01-01T00:00:00Z","windows":[{"id":"session","kind":"session","label":"Session","usedPercent":100}]});
            }
        }
    });
    let fake = runtime::FakeT3::create(&p.env);
    // The runner reads T3's snapshot twice as it starts: once on its own,
    // once for its first wake. Each read is held until the test lets it
    // through.
    std::fs::write(p.env.path("t3-readiness/hold-read"), "").unwrap();
    let _runner = crate::fixtures::conversing::Running::spawn(
        p.env
            .instrukt_process(p.env.home())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );
    crate::common::wait_until(
        "the first snapshot read",
        std::time::Duration::from_secs(20),
        || common::t3_readiness::held_read_open(&p.env, 1),
    );
    common::t3_readiness::release_read(&p.env, 1);
    // The snapshot's marks are applied once its refresh is done: the first
    // profile shows its restriction.
    let availability = || {
        let out = p
            .env
            .run(p.repo.path(), ["agents", "availability"])
            .success();
        serde_json::from_slice::<serde_json::Value>(&out.get_output().stdout).unwrap()
    };
    crate::common::wait_until(
        "the first snapshot's marks",
        std::time::Duration::from_secs(20),
        || {
            availability()
                .as_array()
                .unwrap()
                .iter()
                .any(|mark| mark["profile"] == "claude")
        },
    );
    // Every later read fails, the second one included: the snapshot of t=0
    // is the only one the runner publishes. That read is let through once
    // it stands held, and the runner shows its refresh failing; no refresh
    // is then under way, and every later one fails too, its token not
    // renewed and its read failing.
    std::fs::write(p.env.path("t3-readiness/malformed"), "").unwrap();
    fake.flag("issue-failure", true);
    crate::common::wait_until(
        "the second snapshot read",
        std::time::Duration::from_secs(20),
        || common::t3_readiness::held_read_open(&p.env, 2),
    );
    common::t3_readiness::release_read(&p.env, 2);
    crate::common::wait_until(
        "the second refresh failing",
        std::time::Duration::from_secs(20),
        || readiness_failing(&p),
    );
    // The runner has woken at `at` once its last admission reads it: every
    // wake admits the configuration first and takes its own time after, and
    // wakes run one after another, so none that began earlier is still
    // running and work created from now on is dispatched at `at` or later.
    let woken_at = |at: jiff::Timestamp| {
        crate::common::wait_until(
            "the runner's wake at the moved clock",
            std::time::Duration::from_secs(20),
            || {
                let out = p
                    .env
                    .run(p.env.home(), ["events", "status", "--json"])
                    .success();
                let status: serde_json::Value =
                    serde_json::from_slice(&out.get_output().stdout).unwrap();
                status["admission"]["runner"]["at"]
                    .as_str()
                    .and_then(|last| last.parse::<jiff::Timestamp>().ok())
                    .is_some_and(|last| last >= at)
            },
        );
    };
    // At t=30 min the first profile is still restricted: work created then
    // starts on the second, at t=30 or the minute after.
    now += jiff::SignedDuration::from_mins(30);
    set_clock(now);
    woken_at(now);
    create_change(&p);
    // Creating work wakes no runner here: a wake already under way, or the
    // one the next minute on the clock brings, dispatches it.
    now += jiff::SignedDuration::from_mins(1);
    set_clock(now);
    crate::common::wait_until(
        "the start at t=30",
        std::time::Duration::from_secs(20),
        || p.rt.started_count() == 1,
    );
    assert_eq!(fake.provider("s1"), profile("codex").instance);
    // The start reused the snapshot of t=0: the restriction still expires
    // at t=60 min, and the manual one is as set.
    insta::assert_json_snapshot!("reused-snapshot-quota-marks", availability());
    // At t=61 min its restriction has lapsed: work created then starts on the
    // first profile, at t=61 or the minute after.
    now += jiff::SignedDuration::from_mins(30);
    set_clock(now);
    woken_at(now);
    p.todo([
        "create",
        "sort-docs",
        "Sort the documentation index.",
        "--kind",
        "change",
        "--approved",
    ]);
    now += jiff::SignedDuration::from_mins(1);
    set_clock(now);
    crate::common::wait_until(
        "the start at t=61",
        std::time::Duration::from_secs(20),
        || p.rt.started_count() == 2,
    );
    assert_eq!(fake.provider("s2"), claude);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD4
#[test]
fn runner_wake_loop_updates_proceed_while_writer_lock_is_held() {
    let mut p = Tracked::without_nats(false);
    let global_path = p.env.instrukt_home().join("instrukt.yaml");
    let mut global_text = std::fs::read_to_string(&global_path).unwrap();
    global_text.push_str("modules: {history: false}\n");
    std::fs::write(&global_path, global_text).unwrap();
    let home = instrukt_core::home::Home::at_user_home(p.env.home().into());
    let clock = p.env.path("wake-loop-clock");
    let mut now: jiff::Timestamp = "2030-02-01T00:00:00Z".parse().unwrap();
    let set_clock = |at: jiff::Timestamp| {
        let next = clock.with_extension("next");
        std::fs::write(&next, at.to_string()).unwrap();
        std::fs::rename(&next, &clock).unwrap();
    };
    set_clock(now);
    p.env
        .set_env("INSTRUKT_NOW", &format!("@{}", clock.display()));

    let events_status = |env: &TestEnv| -> serde_json::Value {
        let out = env
            .run(env.home(), ["events", "status", "--json"])
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    };
    let ticks_status = |env: &TestEnv| -> serde_json::Value {
        let out = env.run(env.home(), ["ticks", "status", "--json"]).success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    };

    // Deterministically block RuntimeInvocation::acquire before starting the
    // runner by placing a directory at state/runtime-dispatch.lock so the
    // startup wake takes the skipped-wake path without entering wake() or
    // waiting 120s, giving a race-free barrier before holding writer.lock.
    let dispatch_lock = home.state_dir().join("runtime-dispatch.lock");
    std::fs::create_dir_all(&dispatch_lock).unwrap();

    let runner = crate::fixtures::conversing::Running::spawn(
        p.env
            .instrukt_process(p.env.home())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );

    // Wait for the startup wake to finish its skipped-wake transition and
    // enter the sleep loop (no wake() body ran, so no background writer.lock
    // work is in flight).
    crate::common::wait_until(
        "initial admission and startup skipped wake",
        std::time::Duration::from_secs(20),
        || {
            let status = events_status(&p.env);
            status["admission"]["runner"]["outcome"] == "replaced"
                && status["admission"]["runner"]["at"] == now.to_string()
                && status["skipped_wake"]["at"] == now.to_string()
        },
    );

    // Hold state/writer.lock across admission kept, skipped wake, admission
    // replaced, and skipped-wake clear transitions.
    let writer_lock = instrukt_core::fsx::LockGuard::acquire(
        &home.writer_lock_file(),
        std::time::Duration::from_secs(5),
    )
    .unwrap();

    let project_layer = p.repo.path().join("instrukt.yaml");
    let valid_layer = std::fs::read_to_string(&project_layer).unwrap();

    // 1. Invalid published project layer -> admission outcome "kept" + skipped_wake updated.
    std::fs::write(&project_layer, "schema_version: [\n").unwrap();
    now += jiff::SignedDuration::from_mins(5);
    let kept_at = now;
    set_clock(kept_at);
    let mut kept_status = serde_json::Value::Null;
    crate::common::wait_until(
        "kept admission and skipped wake while writer.lock is held",
        std::time::Duration::from_secs(20),
        || {
            let status = events_status(&p.env);
            let matched = status["admission"]["runner"]["outcome"] == "kept"
                && status["admission"]["runner"]["at"] == kept_at.to_string()
                && status["skipped_wake"]["at"] == kept_at.to_string()
                && status["skipped_wake"]["cause"]
                    .as_str()
                    .is_some_and(|cause| !cause.is_empty());
            if matched {
                kept_status = status;
            }
            matched
        },
    );

    // 2. Restore valid published project layer -> admission outcome "replaced" while still locked.
    std::fs::write(&project_layer, &valid_layer).unwrap();
    now += jiff::SignedDuration::from_mins(5);
    let replaced_at = now;
    set_clock(replaced_at);
    let mut replaced_status = serde_json::Value::Null;
    crate::common::wait_until(
        "replaced admission while writer.lock is held",
        std::time::Duration::from_secs(20),
        || {
            let status = events_status(&p.env);
            let matched = status["admission"]["runner"]["outcome"] == "replaced"
                && status["admission"]["runner"]["at"] == replaced_at.to_string()
                && status["skipped_wake"]["at"] == replaced_at.to_string();
            if matched {
                replaced_status = status;
            }
            matched
        },
    );

    // 3. Unblock dispatch lock -> skipped_wake clears to null while writer.lock is still held.
    std::fs::remove_dir(&dispatch_lock).unwrap();
    now += jiff::SignedDuration::from_mins(5);
    let cleared_at = now;
    set_clock(cleared_at);
    let mut cleared_status = serde_json::Value::Null;
    crate::common::wait_until(
        "skipped_wake cleared while writer.lock is held",
        std::time::Duration::from_secs(20),
        || {
            let status = events_status(&p.env);
            let matched = status["admission"]["runner"]["outcome"] == "replaced"
                && status["admission"]["runner"]["at"] == cleared_at.to_string()
                && status["skipped_wake"].is_null();
            if matched {
                cleared_status = status;
            }
            matched
        },
    );

    // Release writer.lock so the unblocked wake finishes, stop the runner, and
    // verify read-only inspection creates no files or locks in state/.
    drop(writer_lock);
    crate::common::wait_until(
        "unblocked wake finishes recording wakeup after writer.lock release",
        std::time::Duration::from_secs(20),
        || ticks_status(&p.env)["last_wakeup"] == cleared_at.to_string(),
    );
    drop(runner);

    let list_state_entries = || -> Vec<String> {
        let mut entries: Vec<String> = std::fs::read_dir(home.state_dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        entries
    };
    let before_entries = list_state_entries();
    let inspected_status = events_status(&p.env);
    let after_entries = list_state_entries();
    assert_eq!(
        after_entries, before_entries,
        "read-only events status inspection must create no files or locks"
    );
    assert_eq!(
        inspected_status["admission"]["runner"],
        cleared_status["admission"]["runner"]
    );
    assert_eq!(inspected_status["skipped_wake"], serde_json::Value::Null);

    let redact_state = |mut value: serde_json::Value| -> serde_json::Value {
        if let Some(cause) = value["skipped_wake"]["cause"].as_str() {
            let redacted = cause
                .replace(&home.state_dir().display().to_string(), "[STATE]")
                .replace(&home.root().display().to_string(), "[HOME]");
            value["skipped_wake"]["cause"] = serde_json::Value::String(redacted);
        }
        serde_json::json!({
            "admission_runner": value["admission"]["runner"],
            "skipped_wake": value["skipped_wake"],
        })
    };
    insta::assert_json_snapshot!(
        "wake-loop-transitions-while-writer-lock-held",
        serde_json::json!({
            "kept_and_skipped": redact_state(kept_status),
            "replaced_while_skipped": redact_state(replaced_status),
            "cleared_on_unblocked_wake": redact_state(cleared_status),
        })
    );
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD5
#[test]
fn prep_only_autostart_holds_at_build_entry_and_resumes_on_release() {
    let mut project = Tracked::new(true);
    project.repo.write(
        "instrukt.yaml",
        &project.repo.read("instrukt.yaml").replace(
            "autostart: {enabled: true}",
            "autostart: {enabled: true, prep: {enabled: true}, work: {enabled: false}}",
        ),
    );
    project.todo([
        "create",
        "gated-change",
        "Prepare automatically and pause before build.",
        "--kind",
        "change",
        "--approved",
    ]);

    project.tick();
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());

    project.todo_in_session(
        "s1",
        [
            "artifacts",
            "write",
            "gated-change",
            "implementation-plan",
            "Step 1: implement the change.",
        ],
    );
    project.todo_in_session(
        "s1",
        [
            "artifacts",
            "write",
            "gated-change",
            "plan-review-findings",
            "Approved.",
        ],
    );
    project.todo_in_session(
        "s1",
        [
            "stamp",
            "gated-change",
            "--verdict",
            "approve",
            "--phase",
            "plan_review",
        ],
    );

    let held = project.todo(["show", "gated-change"]);

    let sent_before_hold_tick = project.rt.sent_count("s1");
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        1,
        "runner must not start a new session while automatic hold stands: {:?}",
        project.rt.calls()
    );
    assert_eq!(
        project.rt.sent_count("s1"),
        sent_before_hold_tick,
        "runner must not wake the retained orchestrator while automatic hold stands: {:?}",
        project.rt.calls()
    );
    let labels_while_held: Vec<String> = project.github.issue("acme/demo", 1).unwrap()["labels"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["name"].as_str())
        .map(str::to_owned)
        .collect();
    assert!(
        labels_while_held.iter().any(|l| l == "on-hold"),
        "automatic build-entry hold must reflect on-hold on GitHub: {labels_while_held:?}"
    );

    project.todo(["update", "gated-change", "--release"]);
    let released = project.todo(["show", "gated-change"]);

    project.tick();
    assert_eq!(
        project.rt.started_count(),
        1,
        "releasing the hold should wake the retained orchestrator rather than starting a second thread: {:?}",
        project.rt.calls()
    );
    assert_eq!(
        project.rt.sent_count("s1"),
        sent_before_hold_tick + 1,
        "releasing the hold must let the runner pick up the prepared todo into build: {:?}",
        project.rt.calls()
    );
    let resumed = project.todo(["show", "gated-change"]);
    insta::assert_snapshot!(
        "work-gate-held-and-released",
        work::redact(&format!("{held}---\n{released}---\n{resumed}"))
    );
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD6
#[test]
fn master_autostart_disabled_stops_both_prep_and_work_pickup() {
    let project = Tracked::new(false);
    project.repo.write(
        "instrukt.yaml",
        &project.repo.read("instrukt.yaml").replace(
            "autostart: {enabled: false}",
            "autostart: {enabled: false, prep: {enabled: true}, work: {enabled: true}}",
        ),
    );
    project.todo([
        "create",
        "prep-item",
        "Eligible for preparation if master were enabled.",
        "--kind",
        "change",
        "--approved",
    ]);
    project.todo([
        "create",
        "work-item",
        "Eligible for build if master were enabled.",
        "--kind",
        "change",
        "--approved",
    ]);
    project.todo([
        "artifacts",
        "write",
        "work-item",
        "implementation-plan",
        "Prepared plan.",
    ]);
    project.todo([
        "artifacts",
        "write",
        "work-item",
        "plan-review-findings",
        "Approved.",
    ]);
    project.todo([
        "stamp",
        "work-item",
        "--verdict",
        "approve",
        "--phase",
        "plan_review",
    ]);

    project.tick();
    assert_eq!(
        project.rt.started_count(),
        0,
        "master autostart.enabled=false must stop both prep and work pickup: {:?}",
        project.rt.calls()
    );
    assert!(
        !project
            .rt
            .calls()
            .iter()
            .any(|call| call.starts_with("thread ")),
        "expected no thread start or send calls: {:?}",
        project.rt.calls()
    );
    let listing = project.todo(["list"]);
    insta::assert_snapshot!("master-autostart-disabled-list", listing);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD7
#[test]
fn waiting_for_human_approval_wakes_only_on_mention_preserves_task_placement_and_skips_finalized() {
    use crate::fixtures::flavor::REPOSITORY;
    use instrukt_core::state_db::rusqlite::Connection;

    let project = Tracked::new(true);
    project
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "admin");

    // 1. Repository feature waiting for human PRD approval (unclaimed).
    project.todo([
        "create",
        "feat-wait",
        "Wait on human PRD approval.",
        "--kind",
        "feature",
        "--approved",
    ]);
    project.todo([
        "artifacts",
        "write",
        "feat-wait",
        "prd",
        "# PRD\n\nFeature specification.",
    ]);
    project.todo([
        "artifacts",
        "write",
        "feat-wait",
        "prd-review-findings",
        "Approved.",
    ]);
    project.todo([
        "stamp",
        "feat-wait",
        "--verdict",
        "approve",
        "--phase",
        "prd_review",
    ]);

    // 2. `kind: task` todo waiting on human task-plan approval whose bound orchestrator is gone.
    project.todo([
        "create",
        "task-wait",
        "Scheduled cleanup task.",
        "--kind",
        "task",
        "--schedule",
        "cron:0 9 * * *",
        "--approved",
    ]);
    // 3. Finalized todo (`--finalize-ready`, unclaimed) must NOT wake even on mention.
    project.todo([
        "create",
        "done-item",
        "Already finalized change.",
        "--kind",
        "change",
        "--approved",
    ]);
    // Tick once: reflects feat-wait (unmentioned, stays undispatched!) AND starts orchestrators
    // for task-wait and done-item (giving done-item its shared worktree).
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        2,
        "only task-wait and done-item should dispatch; unmentioned feat-wait waiting_for_human_approval must stay undispatched: {:?}",
        project.rt.calls()
    );
    let (task_session, done_session) = if project.rt.opening("s1").contains("task-wait") {
        ("s1", "s2")
    } else {
        ("s2", "s1")
    };
    // Task orchestrator writes task-plan and unclaims (now waiting on human task-plan approval).
    let task_env = ("T3CODE_THREAD_ID", project.rt.native_id(task_session));
    project
        .env
        .instrukt(project.repo.path())
        .env(task_env.0, task_env.1.as_str())
        .args([
            "todo",
            "artifacts",
            "write",
            "task-wait",
            "task-plan",
            "# Task Plan\n\nSteps.",
        ])
        .assert()
        .success();
    project
        .env
        .instrukt(project.repo.path())
        .env(task_env.0, task_env.1.as_str())
        .args(["todo", "update", "task-wait", "--unclaim"])
        .assert()
        .success();
    // Archive task-wait's orchestrator so a mention on task-wait must roll over to a fresh
    // successor without creating a worktree!
    project.rt.archive(task_session);

    // Finalize done-item in its shared worktree, push branch, unclaim, and archive its session.
    let done_wt = project.rt.worktree(done_session).unwrap();
    let done_env = ("T3CODE_THREAD_ID", project.rt.native_id(done_session));
    project
        .env
        .git(&done_wt, ["push", "-u", "origin", "done-item/work"]);
    project.todo([
        "artifacts",
        "write",
        "done-item",
        "implementation-plan",
        "# Plan\n\nChange.",
    ]);
    project
        .env
        .instrukt(&done_wt)
        .env(done_env.0, done_env.1.as_str())
        .args(["todo", "stamp", "done-item", "--build-started"])
        .assert()
        .success();
    project
        .env
        .instrukt(&done_wt)
        .env(done_env.0, done_env.1.as_str())
        .args(["todo", "stamp", "done-item", "--build-complete"])
        .assert()
        .success();
    project.todo([
        "artifacts",
        "write",
        "done-item",
        "review-findings",
        "Approved.",
    ]);
    project
        .env
        .instrukt(&done_wt)
        .env("T3CODE_THREAD_ID", "independent-reviewer-session")
        .args([
            "todo",
            "stamp",
            "done-item",
            "--verdict",
            "approve",
            "--phase",
            "build_review",
        ])
        .assert()
        .success();
    project.todo([
        "artifacts",
        "write",
        "done-item",
        "verification-findings",
        "Tier 0 skip.",
    ]);
    project
        .env
        .instrukt(&done_wt)
        .env(done_env.0, done_env.1.as_str())
        .args([
            "todo",
            "stamp",
            "done-item",
            "--verification",
            "tier_0_skip",
        ])
        .assert()
        .success();
    project
        .env
        .instrukt(&done_wt)
        .env(done_env.0, done_env.1.as_str())
        .args(["todo", "stamp", "done-item", "--finalize-ready"])
        .assert()
        .success();
    project
        .env
        .instrukt(&done_wt)
        .env(done_env.0, done_env.1.as_str())
        .args(["todo", "update", "done-item", "--unclaim"])
        .assert()
        .success();
    project.rt.archive(done_session);

    // (a) Unmentioned tick: feat-wait, task-wait, and done-item all stay undispatched!
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        2,
        "unmentioned waiting_for_human_approval and finalized todos must stay undispatched: {:?}",
        project.rt.calls()
    );

    let issues = project.github.issues(REPOSITORY);
    let issue_of = |slug: &str| -> u64 {
        issues
            .iter()
            .find(|i| i["title"].as_str().unwrap_or_default().contains(slug))
            .unwrap()["number"]
            .as_u64()
            .unwrap()
    };
    let feat_issue = issue_of("feat-wait");
    let task_issue = issue_of("task-wait");
    let done_issue = issue_of("done-item");

    // (b), (c), (d): collaborator mentions `@instruktai-author` on all three!
    project.github.seed_comment(
        REPOSITORY,
        feat_issue,
        "alice",
        "OWNER",
        "@instruktai-author looks good, please approve PRD",
    );
    project.github.seed_comment(
        REPOSITORY,
        task_issue,
        "alice",
        "OWNER",
        "@instruktai-author can you clarify step 2?",
    );
    project.github.seed_comment(
        REPOSITORY,
        done_issue,
        "alice",
        "OWNER",
        "@instruktai-author status check?",
    );

    project.tick();

    // feat-wait and task-wait each started/rolled over an orchestrator (total 4 starts: s1, s2, s3, s4),
    // while done-item did NOT wake any session!
    assert_eq!(
        project.rt.started_count(),
        4,
        "expected feat-wait wake + task-wait rollover (not done-item): {:?}",
        project.rt.calls()
    );

    // Verify `runtime_inputs` carries `github_mention` for feat-wait and task-wait, and NOT done-item.
    let db = Connection::open(project.env.instrukt_home().join("state/instrukt.db")).unwrap();
    let mention_slugs: Vec<String> = {
        let mut st = db
            .prepare(
                "SELECT assignment FROM runtime_inputs WHERE kind='github_mention' ORDER BY rowid",
            )
            .unwrap();
        st.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|res| {
                let v: serde_json::Value = serde_json::from_str(&res.unwrap()).unwrap();
                v["todo_slug"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    assert!(mention_slugs.contains(&"feat-wait".to_owned()));
    assert!(mention_slugs.contains(&"task-wait".to_owned()));
    assert!(!mention_slugs.contains(&"done-item".to_owned()));

    // (c) Verify `task-wait` rollover created ZERO git worktree for `task-wait` (F-4),
    // while `feat-wait` used its `feat-wait/work` worktree!
    let wt_branches: Vec<String> = String::from_utf8(
        std::process::Command::new("git")
            .current_dir(project.repo.path())
            .args(["worktree", "list", "--porcelain"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .lines()
    .filter_map(|line| line.strip_prefix("branch "))
    .map(str::to_owned)
    .collect();
    assert!(
        wt_branches.iter().any(|b| b == "refs/heads/feat-wait/work"),
        "repository todo feat-wait must run in feat-wait/work: {wt_branches:?}"
    );
    assert!(
        wt_branches.iter().all(|b| b != "refs/heads/task-wait/work"),
        "kind: task rollover must stay worktree-less in the project checkout: {wt_branches:?}"
    );

    // (d) Verify `done-item` received a fixed project-App reply naming finalized status
    // (snapshotting GitHub fake comments per project/instrukt/policy/testing Exceptions).
    let done_replies: Vec<String> = project
        .github
        .comments(REPOSITORY, done_issue)
        .into_iter()
        .filter(|c| c["user"]["login"].as_str() == Some("instruktai[bot]"))
        .map(|c| {
            format!(
                "{}: {}",
                c["user"]["login"].as_str().unwrap_or_default(),
                c["body"].as_str().unwrap_or_default()
            )
        })
        .collect();
    insta::assert_snapshot!("rd7-finalized-fixed-reply", done_replies.join("\n---\n"));
}
