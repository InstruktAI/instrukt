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
use common::t3_readiness::{IssuedSession, SessionLabel, SessionScope};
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
    project.repo.commit("chore: disable autostart");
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

#[test]
fn work_claimed_while_github_is_unreachable_is_dispatched_at_once() {
    let mut project = Tracked::new(true);
    create_change(&project);

    project.github.stop().unwrap();
    project.tick();
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());

    project.github.resume().unwrap();
    project.tick();
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    insta::assert_snapshot!(
        "dispatched-while-github-unreachable",
        work::redact(&project.todo(["show", "tidy-imports"]))
    );
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD2
#[test]
fn runner_refuses_without_work_and_runs_when_a_connector_is_admitted() {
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

    // An admitted connector enables run without enabling work tracking or runner.runtime.
    let nats = crate::common::nats::NatsServer::new();
    let slack = crate::fixtures::slack::FakeSlack::start();
    env.set_env("INSTRUKT_SLACK_API_URL", &slack.api_url);
    let _source = crate::fixtures::history::T3Store::create(&env);
    configure_connector_only_company(&env, &nats.declaration(&env, None));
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

fn configure_connector_only_company(env: &TestEnv, nats: &str) {
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nmodules: {{history: false}}\n{nats}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    crate::fixtures::conversing::company_home(
        env,
        "acme",
        crate::fixtures::slack::APP_TOKEN,
        crate::fixtures::slack::BOT_TOKEN,
        &crate::fixtures::conversing::slack_settings("{}", ""),
    );
    crate::fixtures::conversing::publish_company_procedure(env);
}

// Admission reads the transport declaration; these refusals precede connection.
const DECLARED_NATS: &str =
    "nats:\n  local: {url: 'nats://127.0.0.1:1'}\n  seed: '${INSTRUKT_NATS_SEED}'\n";

#[test]
fn a_malformed_company_with_a_connector_cannot_admit_run() {
    let env = TestEnv::new();
    configure_connector_only_company(&env, DECLARED_NATS);
    let company_dir = env.instrukt_home().join("companies/acme");
    let document = company_dir.join("company.yaml");
    let valid = std::fs::read_to_string(&document).unwrap();
    std::fs::write(document, format!("{valid}bogus: 1\n")).unwrap();
    env.git(&company_dir, ["add", "company.yaml"]);
    env.git(
        &company_dir,
        ["commit", "--quiet", "-m", "malformed company"],
    );
    let refused = env.run(env.home(), ["run"]).failure();
    insta::assert_snapshot!(
        "refused-run",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
}

#[test]
fn a_company_connector_alone_does_not_enable_tick() {
    let env = TestEnv::new();
    configure_connector_only_company(&env, DECLARED_NATS);
    env.run(env.home(), ["config", "validate", "--company", "acme"])
        .success();
    let refused = env.run(env.home(), ["tick"]).failure();
    insta::assert_snapshot!(
        "refused-tick",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
}

#[test]
fn sessions_reports_refused_machine_admission_even_with_runtime_configured() {
    let env = TestEnv::new();
    let machine = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(machine.parent().unwrap()).unwrap();
    std::fs::write(
        &machine,
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\nbogus: 1\n",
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
}

const QUOTA_CHOICES: &str = "default: {candidates: [{profile: claude, model: claude-opus-5-5, effort: high}, {profile: codex, model: gpt-6.1-sol, effort: high}, {profile: claude, model: claude-fable-5-2, company_only: true}, {profile: claude, model: claude-haiku-5-5, company_only: true}, {profile: claude, model: claude-sonnet-5-5, company_only: true}]}";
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

// Compare the session reported by the CLI with the launch the runtime accepted.
fn launched_session(project: &Tracked) -> serde_json::Value {
    let [session]: [serde_json::Value; 1] = serde_json::from_str(&chosen(project)).unwrap();
    let native = runtime::FakeT3::create(&project.env);
    assert_eq!(
        native.provider("s1").as_str(),
        session["provider"].as_str().unwrap()
    );
    assert_eq!(native.model("s1"), session["model"].as_str().unwrap());
    assert_eq!(native.title("s1"), session["title"].as_str().unwrap());
    session
}

#[test]
fn an_expired_model_mark_lapses_before_dispatch() {
    let mut p = Tracked::without_nats(true);
    selection_config(&p, QUOTA_CHOICES);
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

#[test]
fn a_task_run_preserves_its_preparer_identity_despite_changed_model_choices() {
    let mut p = Tracked::without_nats(true);
    let preparer = p.authorized_task("selected-task", "2030-01-06T09:00:00Z", &[]);
    let fake = runtime::FakeT3::create(&p.env);
    let original_model = fake.model(&preparer);
    selection_config(
        &p,
        "default: {candidates: [{profile: claude, model: claude-haiku-5-5, effort: high}]}\nroles: {task-preparer: {class: agent, can: [read, worker, record, orchestrate], candidates: [{profile: antigravity, model: gemini-4-neon, effort: high}]}}\n",
    );
    p.tick_at("2030-01-06T09:00:01Z");
    assert_eq!(p.rt.started_count(), 1, "must not launch a fresh session");
    assert_eq!(
        p.rt.sent_count(&preparer),
        1,
        "must wake the preparer in place"
    );
    assert_eq!(
        fake.model(&preparer),
        original_model,
        "preparer retains its original selection"
    );
}

#[test]
fn runner_start_accepts_the_resolved_native_selection_and_placement() {
    let p = Tracked::without_nats(true);
    selection_config(
        &p,
        "default: {candidates: [{profile: claude, model: claude-sonnet-5-5, effort: high}]}\n",
    );
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    let fake = runtime::FakeT3::create(&p.env);
    let session = launched_session(&p);
    let shown: serde_json::Value =
        serde_json::from_str(&p.todo(["show", "tidy-imports", "--json"])).unwrap();
    let branch = shown["ledger"]["workspace"]["branch"].as_str().unwrap();
    insta::assert_json_snapshot!((&session["provider"], &session["model"], &session["title"], branch), @r#"
    [
      "claudeAgent",
      "claude-sonnet-5-5",
      "todo-owner · tidy-imports",
      "tidy-imports/work"
    ]
    "#);
    assert_eq!(fake.branch("s1").as_deref(), Some(branch));
    let upstream = p.repo.git(["rev-parse", "--abbrev-ref", "@{upstream}"]);
    assert_eq!(fake.worktree_base("s1"), upstream);
    assert_eq!(fake.folder("s1"), p.repo.path());
    assert!(fake.worktree("s1").is_dir());
}

#[test]
fn the_procedure_role_selects_its_configured_candidate() {
    let p = Tracked::without_nats(true);
    selection_config(
        &p,
        "default: {candidates: [{profile: claude, model: claude-haiku-5-5, effort: high}]}\nroles: {todo-owner: {class: agent, can: [read, worker, record, orchestrate], candidates: [{profile: antigravity, model: gemini-4-neon, effort: high}]}}\n",
    );
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    let session = launched_session(&p);
    insta::assert_json_snapshot!((&session["provider"], &session["model"]), @r#"
    [
      "antigravity",
      "gemini-4-neon"
    ]
    "#);
}

#[test]
fn capacity_returning_after_total_exhaustion_starts_without_a_phantom_pending_request() {
    let p = Tracked::without_nats(true);
    selection_config(
        &p,
        "default: {candidates: [{profile: codex, model: gpt-6.1-sol, effort: high}]}\n",
    );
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

#[test]
fn a_captured_native_start_retries_the_same_selection_without_an_operator() {
    let p = Tracked::without_nats(true);
    selection_config(
        &p,
        "default: {candidates: [{profile: codex, model: gpt-6.2-astra, effort: high}, {profile: codex, model: gpt-6.1-sol, effort: high}, {profile: claude, model: claude-opus-5-5}]}\n",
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
    selection_config(&p, QUOTA_CHOICES);
    fake.flag("start-failure", false);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    assert_eq!(fake.provider("s1").as_str(), "codex");
    let sessions: serde_json::Value = serde_json::from_str(&chosen(&p)).unwrap();
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    insta::assert_json_snapshot!(sessions[0]["model"], @r#""gpt-6.2-astra""#);
}

#[test]
fn an_unready_profile_is_skipped_before_any_thread_is_created() {
    let p = Tracked::without_nats(true);
    selection_config(&p, QUOTA_CHOICES);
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
}

#[test]
fn a_full_usage_window_marks_that_profiles_models_with_expiry() {
    let p = Tracked::without_nats(false);
    selection_config(&p, QUOTA_CHOICES);
    common::t3_readiness::update(&p.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            if provider["instanceId"] == "claudeAgent" {
                provider["usageLimits"] = serde_json::json!({"checkedAt":"2030-01-01T00:00:00Z","windows":[{"id":"weekly","kind":"weekly","label":"Weekly","usedPercent":100,"resetsAt":"2099-01-01T00:00:00Z"}]});
            }
        }
    });
    p.tick();
    let marks = p
        .env
        .run(p.repo.path(), ["agents", "availability"])
        .success();
    let marks: serde_json::Value = serde_json::from_slice(&marks.get_output().stdout).unwrap();
    assert!(!marks.as_array().unwrap().is_empty());
    insta::assert_json_snapshot!("snapshot-quota-marks", marks);
}

#[test]
fn a_full_window_scoped_to_one_model_marks_only_that_models_family() {
    let p = Tracked::without_nats(false);
    selection_config(&p, QUOTA_CHOICES);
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

#[test]
fn automatic_quota_marks_follow_the_latest_snapshot() {
    let p = Tracked::without_nats(false);
    selection_config(&p, QUOTA_CHOICES);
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

const READ_STARTED: &str = "2030-01-01T00:00:00Z";
const READ_COMPLETED: &str = "2030-01-01T00:30:00Z";

/// Advance the fixture clock only once the real RPC is waiting for its reply.
fn finish_held_read(env: &TestEnv, cmd: &mut std::process::Command, clock: &std::path::Path) {
    let gate = env.path("t3-readiness/hold-read");
    std::fs::write(&gate, "").unwrap();
    let output = std::thread::scope(|scope| {
        let caller = scope.spawn(|| cmd.output().unwrap());
        common::wait_until(
            "the pending readiness read",
            std::time::Duration::from_secs(20),
            || common::t3_readiness::held_read_open(env, 1),
        );
        let next = clock.with_extension("next");
        std::fs::write(&next, READ_COMPLETED).unwrap();
        std::fs::rename(next, clock).unwrap();
        common::t3_readiness::release_read(env, 1);
        caller.join().unwrap()
    });
    assert!(output.status.success(), "{output:?}");
    std::fs::remove_file(gate).unwrap();
}

#[test]
fn compatible_protocol_and_shape_admit_different_release_diagnostics() {
    const PROBE: &str = "INSTRUKT_TEST_READINESS_PROBE";
    // The adapter's command environment and last snapshot are process-wide.
    // Run the public refresh in a subprocess with the fixture's private home.
    if let Ok(mode) = std::env::var(PROBE) {
        use instrukt_runtime::RuntimeAdapter;
        let home = instrukt_core::home::Home::from_env().unwrap();
        let adapter = instrukt_runtime_t3::T3::default();
        let mut readiness = adapter.readiness().unwrap();
        let result = readiness.refresh(&home, &|| {
            std::fs::read_to_string("read-clock")
                .unwrap()
                .parse()
                .unwrap()
        });
        if mode == "malformed" {
            assert!(matches!(
                result,
                Err(instrukt_runtime::RuntimeError::Unavailable {
                    cause: instrukt_runtime::NativeCause::Refused { .. }
                })
            ));
        } else {
            let observed = result.unwrap();
            assert!(!observed.snapshot.providers.is_empty());
            assert_eq!(
                observed.at,
                READ_COMPLETED.parse::<jiff::Timestamp>().unwrap()
            );
        }
        return;
    }
    let env = TestEnv::new();
    let fake = runtime::FakeT3::create(&env);
    let file = common::t3_readiness::state_file(&env);
    let mut state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    state["serverVersion"] = "future-compatible".into();
    std::fs::write(file, state.to_string()).unwrap();
    fake.release("future-cli");
    let probe = |mode| {
        let mut cmd = env.command(&std::env::current_exe().unwrap(), env.home());
        cmd.args([
            "--exact",
            "work_dispatch::compatible_protocol_and_shape_admit_different_release_diagnostics",
        ])
        .env(PROBE, mode);
        cmd
    };
    let clock = env.home().join("read-clock");
    std::fs::write(&clock, READ_STARTED).unwrap();
    finish_held_read(&env, &mut probe("compatible"), &clock);
    assert_eq!(assert_readiness_revocation(&env, true), 1);
    std::fs::write(env.path("t3-readiness/malformed"), "").unwrap();
    let output = probe("malformed").output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(assert_readiness_revocation(&env, true), 2);
}

#[test]
fn two_starts_share_one_readiness_credential_and_fall_back_to_the_same_available_model() {
    let p = Tracked::without_nats(true);
    selection_config(
        &p,
        "default: {candidates: [{profile: claude, model: not-reported, effort: high}, {profile: claude, model: claude-opus-5-5, effort: high}, {profile: codex, model: gpt-6.1-sol}]}\n",
    );
    create_change(&p);
    flavor::change(&p, "second-change");
    p.tick();
    let threads: serde_json::Value = serde_json::from_str(&chosen(&p)).unwrap();
    assert_eq!(p.rt.started_count(), 2);
    assert_eq!(threads.as_array().unwrap().len(), 2);
    assert_eq!(threads[0]["model"], threads[1]["model"]);
    insta::assert_json_snapshot!("reported-chain-fallback", threads[0]["model"]);
    assert_eq!(assert_readiness_revocation(&p.env, true), 1);
    assert_eq!(
        assert_auth_session_revocation(
            &p.env,
            SessionLabel::KeyedLaunch,
            SessionScope::Operate,
            true
        ),
        2
    );
    let request: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(p.env.path("t3-readiness/request.json")).unwrap(),
    )
    .unwrap();
    insta::assert_json_snapshot!("readiness-rpc-envelope", request);
}

#[test]
fn native_auto_selection_does_not_require_a_reported_model_slug() {
    let p = Tracked::without_nats(true);
    selection_config(
        &p,
        "default: {candidates: [{profile: claude, model: auto, effort: high}]}\n",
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

#[test]
fn quota_without_a_reset_records_one_hour_and_preserves_a_manual_restriction() {
    let mut p = Tracked::without_nats(false);
    let clock = p.env.path("read-clock");
    std::fs::write(&clock, READ_STARTED).unwrap();
    p.env
        .set_env("INSTRUKT_NOW", &format!("@{}", clock.display()));
    selection_config(&p, QUOTA_CHOICES);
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
    finish_held_read(
        &p.env,
        p.env.instrukt_process(p.env.home()).arg("tick"),
        &clock,
    );
    // Reading the stored marks later must still show one hour from observation.
    std::fs::write(&clock, "2030-01-01T00:50:00Z").unwrap();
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

fn assert_readiness_revocation(env: &TestEnv, revoked: bool) -> usize {
    assert_auth_session_revocation(env, SessionLabel::Readiness, SessionScope::Read, revoked)
}

fn assert_auth_session_revocation(
    env: &TestEnv,
    label: SessionLabel,
    scope: SessionScope,
    revoked: bool,
) -> usize {
    let fake = runtime::FakeT3::create(env);
    let mut found = 0;
    for entry in std::fs::read_dir(env.path("t3-readiness/tokens")).unwrap() {
        let path = entry.unwrap().path();
        let token = IssuedSession::read(&path);
        if token.label == label {
            found += 1;
            assert_eq!(token.scope, scope);
            assert_eq!(token.revoked, revoked);
            assert!(fake.revoke_attempts(path.file_stem().unwrap().to_str().unwrap()) > 0);
        }
    }
    assert!(found > 0, "no credential issued for {label:?}");
    found
}

#[test]
fn malformed_readiness_does_not_block_start_and_its_token_is_revoked() {
    let p = Tracked::without_nats(true);
    std::fs::write(p.env.path("t3-readiness/malformed"), "").unwrap();
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    // The tick's readiness ended with it: no worker is shown.
    assert!(!readiness_failing(&p));
    assert_readiness_revocation(&p.env, true);
}

#[test]
fn a_failed_readiness_token_revocation_does_not_block_start() {
    let p = Tracked::without_nats(true);
    runtime::FakeT3::create(&p.env).flag("revoke-failure", true);
    create_change(&p);
    p.tick();
    assert_eq!(p.rt.started_count(), 1);
    assert!(!readiness_failing(&p));
    assert_readiness_revocation(&p.env, false);
}

#[test]
fn a_successfully_probed_codex_custom_configuration_needs_no_openai_login() {
    let p = Tracked::without_nats(true);
    selection_config(
        &p,
        "default: {candidates: [{profile: codex, model: gpt-6.1-sol, effort: high}]}\n",
    );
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

#[test]
fn an_unknown_native_descriptor_keeps_start_pending_until_supported() {
    let p = Tracked::without_nats(true);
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

#[test]
fn a_reused_snapshot_never_renews_a_lapsed_quota_restriction() {
    let mut p = Tracked::new(true);
    selection_config(&p, QUOTA_CHOICES);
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
    p.env
        .run(
            p.repo.path(),
            [
                "agents",
                "status",
                "antigravity",
                "unavailable",
                "--model",
                "gemini-4-neon",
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
    p.repo.commit("test: invalid project layer");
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
    p.repo.commit("test: restore valid project layer");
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
    // verify inspection leaves durable state and locks unchanged.
    drop(writer_lock);
    crate::common::wait_until(
        "unblocked wake finishes recording wakeup after writer.lock release",
        std::time::Duration::from_secs(20),
        || ticks_status(&p.env)["last_wakeup"] == cleared_at.to_string(),
    );
    drop(runner);

    // SQLite can recreate its shared-memory index and empty WAL on a read.
    let before = common::Snapshot::over(vec![], vec![home.state_dir()]);
    let inspected_status = events_status(&p.env);
    let changed = before.changed_excluding_sqlite_read_sidecars();
    assert!(
        changed.is_empty(),
        "read-only events status inspection changed {changed:?}"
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
    project.env.set_env("T3CODE_THREAD_ID", "s1");
    project
        .env
        .instrukt(project.repo.path())
        .args(["todo", "stamp", "gated-change", "--build-started"])
        .assert()
        .failure();
    project.env.remove_env("T3CODE_THREAD_ID");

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
    let labels_while_held: Vec<String> =
        project.github.issue("acme/demo", 1).unwrap().unwrap()["labels"]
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
        project.rt.thread_calls().is_empty(),
        "unexpected thread operations: {:?}",
        project.rt.calls()
    );
    let listing = project.todo(["list"]);
    insta::assert_snapshot!("master-autostart-disabled-list", listing);
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD9
#[test]
fn pickup_starts_todos_up_to_the_projects_limit_and_the_next_when_one_is_held() {
    let project = Tracked::new(true);
    project.repo.write(
        "instrukt.yaml",
        &project.repo.read("instrukt.yaml").replace(
            "autostart: {enabled: true}",
            "autostart: {enabled: true}, max_active_todos: 2",
        ),
    );
    project.repo.commit("chore: work on two todos at once");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    for slug in ["first-item", "second-item", "third-item"] {
        project.todo([
            "create",
            slug,
            "Sort the imports of every module.",
            "--kind",
            "change",
            "--approved",
        ]);
    }

    project.tick();
    project.tick();

    assert_eq!(project.rt.started_count(), 2, "{:?}", project.rt.calls());
    insta::assert_snapshot!("active-limit-reached", project.todo(["list"]));

    project.todo([
        "update",
        "first-item",
        "--hold",
        "--reason",
        "Waits for the module layout.",
        "--needs-human",
        "true",
    ]);
    project.tick();

    assert_eq!(project.rt.started_count(), 3, "{:?}", project.rt.calls());
    insta::assert_snapshot!("active-limit-freed", project.todo(["list"]));
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD7
#[test]
fn waiting_for_human_approval_wakes_only_on_mention_preserves_task_placement_and_skips_finalized() {
    use crate::fixtures::flavor::REPOSITORY;
    use instrukt_core::state_db::rusqlite::Connection;

    let project = Tracked::new(true);
    project
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "admin")
        .unwrap();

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
    project.todo_as(
        "prd-reviewer-1",
        [
            "stamp",
            "feat-wait",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );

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

    let issues = project.github.issues(REPOSITORY).unwrap();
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
    project
        .github
        .seed_comment(
            REPOSITORY,
            feat_issue,
            "alice",
            "OWNER",
            "@instruktai-author looks good, please approve PRD",
        )
        .unwrap();
    project
        .github
        .seed_comment(
            REPOSITORY,
            task_issue,
            "alice",
            "OWNER",
            "@instruktai-author can you clarify step 2?",
        )
        .unwrap();
    project
        .github
        .seed_comment(
            REPOSITORY,
            done_issue,
            "alice",
            "OWNER",
            "@instruktai-author status check?",
        )
        .unwrap();

    project.tick_sweep();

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
    let wt_branches: Vec<String> =
        instrukt_core::git::run(project.repo.path(), ["worktree", "list", "--porcelain"])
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
        .unwrap()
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

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD8
#[test]
fn runner_admits_only_committed_default_branch_project_configuration() {
    let project = Tracked::new(true);
    let committed_yaml = project.repo.read("instrukt.yaml");

    // 1. Dirty/uncommitted edit (invalid YAML and changed autostart) is ignored by runner admission.
    project.todo([
        "create",
        "dirty-ignored",
        "Should still dispatch from committed main.",
        "--kind",
        "change",
        "--approved",
    ]);
    project.repo.write("instrukt.yaml", "schema_version: [\n");
    project.tick();
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    let status: serde_json::Value = serde_json::from_slice(
        &project
            .env
            .run(project.env.home(), ["events", "status", "--json"])
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(status["admission"]["findings"], serde_json::json!([]));

    // 2. Valid change committed to `main` (disabling autostart) IS admitted on the next wake.
    project.repo.write(
        "instrukt.yaml",
        &committed_yaml.replace("autostart: {enabled: true}", "autostart: {enabled: false}"),
    );
    project.repo.commit("chore: disable autostart on main");
    project.todo([
        "create",
        "committed-deliberate",
        "Should await deliberate pickup after main commit.",
        "--kind",
        "change",
        "--approved",
    ]);
    project.tick();
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());

    // 3. Committed symbolic link in place of `instrukt.yaml` on `main` is refused fail-closed.
    #[cfg(unix)]
    {
        let outside = project.env.path("outside-instrukt.yaml");
        std::fs::write(&outside, &committed_yaml).unwrap();
        let config_path = project.repo.path().join("instrukt.yaml");
        std::fs::remove_file(&config_path).unwrap();
        std::os::unix::fs::symlink(&outside, &config_path).unwrap();
        project.repo.commit("test: symlinked instrukt.yaml");

        let refused_status: serde_json::Value = serde_json::from_slice(
            &project
                .env
                .run(project.env.home(), ["events", "status", "--json"])
                .success()
                .get_output()
                .stdout,
        )
        .unwrap();
        assert_eq!(
            refused_status["admission"]["error"],
            serde_json::Value::Null
        );
        let projects = refused_status["admission"]["projects"].as_array().unwrap();
        assert!(
            projects.iter().all(|p| p["project"] != "demo"),
            "symlinked project must be withheld from admitted projects: {projects:?}"
        );
        let findings = refused_status["admission"]["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0]["document"], serde_json::json!(config_path));
        assert_eq!(findings[0]["key"], serde_json::json!(""));
        let config_raw = config_path.display().to_string();
        let config_canonical = config_path
            .canonicalize()
            .unwrap_or_else(|_| config_path.clone())
            .display()
            .to_string();
        let redacted_message = findings[0]["message"]
            .as_str()
            .unwrap()
            .replace(&config_canonical, "[PROJECT_YAML]")
            .replace(&config_raw, "[PROJECT_YAML]");
        insta::assert_snapshot!(
            redacted_message,
            @"[PROJECT_YAML] is a symbolic link, and committed configuration documents are never read through one; replace it with the regular file itself"
        );
    }
}

// spec: project/instrukt/spec/feature/runner/work-dispatch UC-RD10
#[test]
fn omitted_max_active_todos_has_no_built_in_limit_and_relies_on_host_room() {
    use common::t3_readiness::_room;

    let project = Tracked::new(true);
    let effective = project
        .env
        .run(project.repo.path(), ["config", "get"])
        .success();
    let effective_text = String::from_utf8_lossy(&effective.get_output().stdout);
    assert!(
        !effective_text.contains("max_active_todos"),
        "omitted runner.max_active_todos must have no built-in default:\n{effective_text}"
    );

    for index in 1..=6 {
        project.todo([
            "create",
            &format!("item-{index}"),
            "Deliver the approved change.",
            "--kind",
            "change",
            "--approved",
        ]);
    }

    project.tick();
    assert_eq!(
        project.rt.started_count(),
        6,
        "without runner.max_active_todos, calm host room must admit past the former default of 5: {:?}",
        project.rt.calls()
    );

    // Host pressure alone stops new starts once the computer has no room.
    _room::grade(&project.env, "cpu", "elevated");
    project.todo([
        "create",
        "item-7",
        "Wait until pressure clears.",
        "--kind",
        "change",
        "--approved",
    ]);
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        6,
        "elevated pressure must still hold back new starts when no count limit is set"
    );

    _room::grade(&project.env, "cpu", "none");
    project.tick();
    assert_eq!(
        project.rt.started_count(),
        7,
        "new starts must resume once pressure returns to none"
    );
}
