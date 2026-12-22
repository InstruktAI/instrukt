#![allow(clippy::unwrap_used, reason = "test setup and assertions")]

use crate::common;
use common::TestEnv;
use instrukt_core::config::Agents;

const CONFIG: &str = r#"
schema_version: 5
default:
  candidates:
    - {profile: personal, model: ordinary, effort: high}
    - {profile: work, model: spare, effort: low, serviceTier: flex}
roles:
  inherited: {}
  builder:
    candidates:
      - {profile: work, model: first, effort: high, serviceTier: priority}
      - {profile: personal, model: second, effort: medium}
      - {profile: work, model: third, effort: low}
profiles:
  personal: {instance: codex-personal, kind: codex}
  work: {instance: codex-work, kind: codex}
"#;

// spec: project/instrukt/spec/feature/configuration/agent-selection UC-AS1
#[test]
fn role_choices_interleave_accounts_and_inherit_default() {
    let env = TestEnv::new();
    env.run(env.home(), ["config", "init", "--global"])
        .success();
    std::fs::write(env.instrukt_home().join("agents.yaml"), CONFIG).unwrap();
    let inspect = |args: &[&str]| -> serde_json::Value {
        serde_json::from_slice(&env.run(env.home(), args).success().get_output().stdout).unwrap()
    };
    let shown = inspect(&["config", "show", "agents"]);
    let listed = inspect(&["agents", "list"]);
    let source: serde_json::Value = serde_yaml_ng::from_str(CONFIG).unwrap();
    let expected = &source["roles"]["builder"]["candidates"];
    assert_eq!(&shown["roles"]["builder"]["candidates"], expected);
    assert_eq!(&listed["roles"]["builder"]["candidates"], expected);
    assert_eq!(
        listed["roles"]["inherited"]["candidates"],
        source["default"]["candidates"]
    );
    let agents = Agents::parse(CONFIG).unwrap();
    let check_choices = |role: &str, choices: &serde_json::Value| {
        let picks = agents.select(Some(role), None).unwrap();
        let choices = choices.as_array().unwrap();
        assert_eq!(picks.len(), choices.len());
        for (pick, choice) in picks.iter().zip(choices) {
            let profile = &source["profiles"][choice["profile"].as_str().unwrap()];
            assert_eq!(choice["profile"], pick.profile.as_str());
            assert_eq!(profile["instance"], pick.instance.as_str());
            assert_eq!(profile["kind"], serde_json::to_value(pick.kind).unwrap());
            assert_eq!(choice["model"], pick.model);
            assert_eq!(choice["effort"], serde_json::to_value(pick.effort).unwrap());
            assert_eq!(choice.get("serviceTier"), pick.options.get("serviceTier"));
        }
    };
    check_choices("builder", expected);
    check_choices("unknown", &source["default"]["candidates"]);
}

#[test]
fn company_routes_require_a_readable_catalogue_and_declared_accounts() {
    // The machine's agents.yaml declares every profile a company names, and
    // a company that names `profiles` names at least one.
    let env = TestEnv::new();
    env.run(env.home(), ["config", "init", "--global"])
        .success();
    env.run(env.home(), ["config", "init", "--company", "acme"])
        .success();
    for (case, profiles) in [("undeclared", "[undeclared-profile]"), ("empty", "[]")] {
        let revision = env
            .run(
                env.home(),
                ["config", "get", "--company", "acme", "--revision"],
            )
            .success();
        let revision = String::from_utf8_lossy(&revision.get_output().stdout)
            .trim()
            .to_owned();
        let refused = env
            .run(
                env.home(),
                [
                    "config",
                    "patch",
                    "--company",
                    "acme",
                    "--revision",
                    &revision,
                    "--yaml",
                    &format!("profiles: {profiles}"),
                ],
            )
            .failure();
        insta::assert_snapshot!(
            format!("company-profiles-{case}"),
            String::from_utf8_lossy(&refused.get_output().stderr).replace(
                env.path("").to_str().unwrap().trim_end_matches('/'),
                "[TMP]"
            )
        );
    }
    // With profiles named, a catalogue that cannot be read leaves them
    // unchecked: that is the company's finding.
    crate::fixtures::conversing::patch_company(&env, "acme", "profiles: [claude]");
    std::fs::write(env.instrukt_home().join("agents.yaml"), "default: [").unwrap();
    let unchecked = env
        .run(env.home(), ["config", "validate", "--company", "acme"])
        .failure();
    insta::assert_snapshot!(
        "company-profiles-unreadable-catalogue",
        String::from_utf8_lossy(&unchecked.get_output().stdout).replace(
            env.path("").to_str().unwrap().trim_end_matches('/'),
            "[TMP]"
        )
    );
}

// spec: project/instrukt/spec/feature/configuration/agent-selection UC-AS3
#[test]
fn open_models_accept_native_options_but_reject_malformed_shapes() {
    assert!(Agents::parse(CONFIG).is_ok());
    assert!(Agents::parse(&CONFIG.replace("effort: high", "effort: null")).is_err());
    assert!(Agents::parse(&CONFIG.replace("profile: work", "profile: absent")).is_err());
    assert!(Agents::parse(&CONFIG.replace("effort: high", "effort: invalid")).is_err());
    assert!(Agents::parse(&CONFIG.replace("effort: high", "reasoningEffort: high")).is_err());
    assert!(Agents::parse(&CONFIG.replace("kind: codex", "kind: unknown")).is_err());
    // The file names `builder`; every other role it configures through the
    // shipped defaults has an installed procedure here.
    let agents = Agents::parse(CONFIG).unwrap();
    let installed: Vec<&str> = agents
        .roles
        .keys()
        .map(String::as_str)
        .filter(|role| *role != "builder")
        .collect();
    assert_eq!(agents.undeclared_roles(&installed), vec!["builder"]);
    // An invalid native option value is a validation finding.
    let env = TestEnv::new();
    env.run(env.home(), ["config", "init", "--global"])
        .success();
    common::agent_profiles(
        &env,
        "default:\n  candidates: [{profile: codex, model: gpt-6.1-sol, effort: high, serviceTier: imaginary}]\n",
    );
    let result = env
        .run(env.home(), ["config", "validate", "--global"])
        .failure();
    insta::assert_snapshot!(
        "unknown-option-finding",
        String::from_utf8_lossy(&result.get_output().stdout).replace(
            env.path("").to_str().unwrap().trim_end_matches('/'),
            "[TMP]"
        )
    );
}

// spec: project/instrukt/spec/feature/configuration/agent-selection UC-AS4
#[test]
fn a_file_overriding_one_roles_candidates_leaves_every_other_role_on_its_shipped_selection() {
    use crate::common::nats::NatsServer;
    use crate::fixtures::{documented, event_transport::Computer, runtime::FakeT3};
    use instrukt_core::config::SHIPPED_AGENTS;
    let computer = Computer::new();
    let runtime = FakeT3::create(&computer.env);
    let nats = NatsServer::new();
    computer.config(&nats, None);
    std::fs::write(
        computer.env.instrukt_home().join("agents.yaml"),
        "schema_version: 5\nroles:\n  plan-reviewer: {candidates: [{profile: codex, model: gpt-6.1-sol, effort: high}]}\n",
    )
    .unwrap();
    // Work for each role: a procedure of that role answering its own fact.
    for (name, role, fact) in [
        ("own-choice", "plan-reviewer", "example.overridden"),
        ("shipped-choice", "builder", "example.shipped"),
    ] {
        computer.project.write(
            &format!("docs/domain/reactions/procedure/{name}.md"),
            &documented::snippet(
                "procedure",
                name,
                "Answer a fact.",
                &format!("role: {role}\nsubscription_home: project\nsubscriptions: [{fact}]\n"),
                &[],
                "Inspect the current fact.\n",
            ),
        );
    }
    computer.project.commit("docs: publish work for two roles");
    documented::sync(&computer.env, &computer.project);
    computer.tick();
    let shipped = Agents::parse(SHIPPED_AGENTS).unwrap();
    let selected = |agents: &Agents, role: &str| {
        let model = agents.select(Some(role), None).unwrap().remove(0);
        (model.instance.to_string(), model.model)
    };
    let edited = Agents::parse(
        &std::fs::read_to_string(computer.env.instrukt_home().join("agents.yaml")).unwrap(),
    )
    .unwrap();
    // One fact at a time: the thread it starts belongs to the role answering
    // that fact, recognised by arriving after the threads already running.
    let answer = |fact: &str, running: &[String]| {
        let event = serde_json::json!({"id":fact,"type":fact,"source":computer.computer(),"subject":"todo:sample","home":"project:fork","home_owner":"unresolved","time":"2026-11-05T00:00:00Z","data":{}});
        nats.publish(
            instrukt_runner::transport::EventScope::Local.subject(),
            fact,
            event.to_string().as_bytes(),
        );
        computer.tick();
        let started: Vec<String> = runtime
            .threads()
            .into_iter()
            .filter(|id| !running.contains(id))
            .collect();
        assert_eq!(started.len(), 1);
        started[0].clone()
    };
    // A thread starts on its whole candidate: shipped effort is
    // `high`, sent as the harness's native option.
    assert_ne!(
        selected(&edited, "plan-reviewer"),
        selected(&shipped, "plan-reviewer")
    );
    let own = answer("example.overridden", &[]);
    assert_eq!(
        (runtime.provider(&own).to_string(), runtime.model(&own)),
        selected(&edited, "plan-reviewer")
    );
    assert_eq!(
        runtime.options(&own),
        serde_json::json!([{"id":"reasoningEffort","value":"high"}])
    );
    let kept = answer("example.shipped", std::slice::from_ref(&own));
    assert_eq!(
        (runtime.provider(&kept).to_string(), runtime.model(&kept)),
        selected(&shipped, "builder")
    );
    assert_eq!(
        runtime.options(&kept),
        serde_json::json!([{"id":"thought_level","value":"high"}])
    );
}

/// The reviewer order of the tests below: one vendor through two apps, with
/// another vendor between them.
const REVIEWERS: &str = "[{profile: kiro, model: claude-opus-5.5}, {profile: codex, model: gpt-6-astra, effort: high}, {profile: claude, model: claude-opus-5-5, effort: high}]";

// spec: project/instrukt/spec/feature/configuration/agent-selection UC-AS6
#[test]
fn work_is_checked_by_another_provider_than_made_it_while_one_is_available() {
    let crew = crate::fixtures::workflow::Crew::new();
    common::agent_profiles(
        &crew.project.env,
        &format!(
            "roles: {{plan-reviewer: {{candidates: {REVIEWERS}}}, planner: {{candidates: {REVIEWERS}}}}}\n"
        ),
    );
    // The owner runs a Claude model through an app of another company.
    crew.runtime.open_session_in("lead-1", crew.root());
    let runtime = crew.runtime.fake();
    runtime.change("lead-1", "providerInstanceId", "antigravity".into());
    runtime.change("lead-1", "model", "claude-opus-5-5".into());
    let slug = "independent-check";
    crew.project
        .create(slug, "change", "Have the plan checked independently.");
    crew.next("prepare", slug);
    let tree = crew.phase_workspace(slug, true);
    let check = || -> serde_json::Value {
        let out = crew
            .project
            .env
            .instrukt(&tree)
            .args(["todo", "attempt", slug, "--role", "plan-reviewer"])
            .args(["--procedure", "crew/procedure/review-plan"])
            .args(["--args", slug, "--brief", "-", "--json"])
            .write_stdin("Take the resolved selection.")
            .assert()
            .success();
        serde_json::from_slice::<serde_json::Value>(&out.get_output().stdout).unwrap()["selection"]
            .clone()
    };
    let checked = check();
    crew.todo([
        "attempt",
        slug,
        "--role",
        "plan-reviewer",
        "--attempt",
        "1",
        "--not-started",
        "--reason",
        "Rejected before creation.",
    ]);
    crew.project
        .env
        .run(
            crew.root(),
            [
                "agents",
                "status",
                "codex",
                "unavailable",
                "--reason",
                "quota",
            ],
        )
        .success();
    let alone = check();
    let made = crew
        .project
        .env
        .run(crew.root(), ["agents", "select", "planner"])
        .success();
    let made: serde_json::Value = serde_json::from_slice(&made.get_output().stdout).unwrap();
    assert_eq!(
        [&checked, &alone, &made].map(|choice| &choice["profile"]),
        ["codex", "kiro", "kiro"]
    );
}

#[test]
fn an_agent_asking_for_a_reviewer_gets_another_provider_than_its_own() {
    use crate::fixtures::runtime::{FakeRuntime, global_layer};
    let env = TestEnv::new();
    let runtime = FakeRuntime::new(&env, "rt", false);
    global_layer(&env, "", &[&runtime]);
    common::agent_profiles(
        &env,
        &format!("roles: {{commit-reviewer: {{candidates: {REVIEWERS}}}}}\n"),
    );
    runtime.open_session("author");
    let select = |model: &str| -> serde_json::Value {
        runtime.fake().change("author", "model", model.into());
        let out = env
            .instrukt(env.home())
            .env("T3CODE_THREAD_ID", "author")
            .args(["agents", "select", "commit-reviewer"])
            .assert()
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    };
    insta::assert_json_snapshot!("reviewer-for-a-claude-author", select("claude-opus-5-5"));
    assert_eq!(select("gpt-6-astra")["profile"], "kiro");
}
