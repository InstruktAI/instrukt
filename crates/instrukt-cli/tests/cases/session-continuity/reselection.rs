//! What the running sessions of a role do when the role's choices change.
use crate::common::{self, TestEnv};
use crate::fixtures::conversing::{Company, wait};
use crate::fixtures::documented;
use crate::fixtures::flavor::{Tracked, change};
use crate::fixtures::runtime::FakeT3;
use crate::procedure_event_delivery::Responsibility;
use serde_json::Value;

const FIRST: [&str; 3] = ["codex", "gpt-6.1-sol", "high"];
const OTHER: [&str; 3] = ["claude", "claude-opus-5-5", "high"];

/// Gives each role exactly its one choice, as `profile`, `model`, `effort`.
fn choose(env: &TestEnv, roles: &[(&str, [&str; 3])]) {
    let roles: Vec<String> = roles
        .iter()
        .map(|(role, [profile, model, effort])| {
            format!(
                "{role}: {{candidates: [{{profile: {profile}, model: {model}, effort: {effort}}}]}}"
            )
        })
        .collect();
    common::agent_profiles(env, &format!("roles: {{{}}}", roles.join(", ")));
}

/// What a thread runs on and how many messages it received.
fn runs_on(runtime: &FakeT3, thread: &str) -> String {
    let options = runtime.options(thread);
    let effort = options
        .as_array()
        .and_then(|options| options.first())
        .map_or("-", |option| option["value"].as_str().unwrap());
    format!(
        "{} {} {effort}, {} messages",
        runtime.provider(thread),
        runtime.model(thread),
        runtime.message_count(thread)
    )
}

/// The changes the runtime was asked for: the thread's selection asked, and
/// whether it was refused. No command is ever repeated.
fn asked(runtime: &FakeT3) -> Vec<String> {
    let asked: Vec<Value> = std::fs::read_to_string(runtime.state_dir().join("selection-changes"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let commands: std::collections::BTreeSet<&str> = asked
        .iter()
        .map(|change| change["command"].as_str().unwrap())
        .collect();
    assert_eq!(commands.len(), asked.len());
    asked
        .iter()
        .map(|change| {
            format!(
                "{} {}",
                change["selection"]["model"].as_str().unwrap(),
                if change["refused"].is_null() {
                    "set"
                } else {
                    "refused"
                }
            )
        })
        .collect()
}

/// The changes that wait or were set aside, as `instrukt events status`
/// shows them.
fn findings(r: &Responsibility) -> Vec<String> {
    let shown = r
        .computer
        .env
        .run(r.computer.project.path(), ["events", "status", "--json"])
        .success();
    let status: Value = serde_json::from_slice(&shown.get_output().stdout).unwrap();
    let failures = |rows: &Value| -> Vec<String> {
        rows.as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["failure"].as_str())
            .map(|failure| failure.replace(&r.runtime.native_id("s1"), "[THREAD]"))
            .collect()
    };
    let mut found = failures(&status["input_findings"]);
    found.extend(failures(&status["set_aside"]["recent"]));
    found
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS32
#[test]
fn every_session_of_a_changed_role_continues_on_its_new_choice() {
    let tracked = Tracked::new(true);
    tracked.repo.write(
        "docs/domain/acme/procedure/respond.md",
        &documented::snippet(
            "procedure",
            "Respond",
            "Handle external facts.",
            "role: responder\nsubscription_home: project\nsubscriptions: [example.changed]\n",
            &[],
            "Inspect the current fact.\n",
        ),
    );
    tracked.repo.commit("docs: publish a standing agent");
    documented::sync(&tracked.env, &tracked.repo);
    change(&tracked, "parser");
    let Tracked {
        env,
        github: _github,
        repo,
        rt: _rt,
        ..
    } = tracked;
    choose(
        &env,
        &["todo-owner", "responder", "company-agent"].map(|role| (role, FIRST)),
    );
    let mut c = Company::on(env, "", "", "");
    let global = c.env.instrukt_home().join("instrukt.yaml");
    let text = std::fs::read_to_string(&global).unwrap();
    let screened = "runner: {runtime: t3, disk_headroom_floor: 1}\nllm: {screening: [{url: 'http://127.0.0.1:1/v1', model: test-screener}]}";
    std::fs::write(&global, text.replace("runner: {runtime: t3}", screened)).unwrap();
    let own = c.runtime.developer_starts_in(repo.path());
    c.runtime.change(&own, "providerInstanceId", "codex".into());
    c.runtime.change(&own, "model", "gpt-own".into());

    // One session of each role, started as its work arrives.
    c.run();
    c.slack.direct("D30", "USTEVEN", "Is the report ready?");
    let publish = |c: &Company, id: &str| {
        let computer =
            std::fs::read_to_string(c.env.instrukt_home().join("state/machine-id")).unwrap();
        let event = serde_json::json!({"id":id,"type":"example.changed","source":computer.trim(),"subject":"todo:demo","home":"project:demo","home_owner":"unresolved","time":"2026-11-05T00:00:00Z","data":{}});
        c.nats.as_ref().unwrap().publish(
            instrukt_runner::transport::EventScope::Local.subject(),
            id,
            event.to_string().as_bytes(),
        );
    };
    wait("the orchestrator and the conversation", || {
        c.runtime.threads().len() == 3
    });
    publish(&c, "first");
    wait("the standing agent", || c.runtime.threads().len() == 4);
    let bound = |c: &Company, prefix: &str| {
        let mut threads = c.runtime.threads();
        threads.retain(|id| *id != own && c.runtime.key(id).starts_with(prefix));
        assert_eq!(threads.len(), 1, "{prefix}");
        threads.remove(0)
    };
    let orchestrator = bound(&c, "instrukt:todo:");
    let standing = bound(&c, "instrukt:standing:");
    let conversation = bound(&c, "instrukt:conversation:");
    c.finish_turn(&conversation, 0, "The report is ready.");
    c.runtime.finish(&standing, "completed", "Handled.");
    wait("the answer", || c.answer_bodies().len() == 1);
    c.stop_runner();

    let tick = |c: &Company| {
        c.env.run(c.env.home(), ["tick"]).success();
        c.env.run(c.env.home(), ["tick"]).success();
        assert_eq!(c.runtime.threads().len(), 4);
        [
            ("orchestrator", &orchestrator),
            ("standing", &standing),
            ("conversation", &conversation),
            ("the developer's own", &own),
        ]
        .map(|(name, thread)| format!("{name}: {}", runs_on(&c.runtime, thread)))
        .join("\n")
    };
    insta::assert_snapshot!(tick(&c), @"
    orchestrator: codex gpt-6.1-sol high, 1 messages
    standing: codex gpt-6.1-sol high, 2 messages
    conversation: codex gpt-6.1-sol high, 1 messages
    the developer's own: codex gpt-own -, 1 messages
    ");
    // Only the effort differs, and the orchestrator is in the middle of a run.
    choose(
        &c.env,
        &[
            ("todo-owner", ["codex", "gpt-6.1-sol", "medium"]),
            ("responder", FIRST),
            ("company-agent", FIRST),
        ],
    );
    insta::assert_snapshot!(tick(&c), @"
    orchestrator: codex gpt-6.1-sol medium, 1 messages
    standing: codex gpt-6.1-sol high, 2 messages
    conversation: codex gpt-6.1-sol high, 1 messages
    the developer's own: codex gpt-own -, 1 messages
    ");
    choose(
        &c.env,
        &[
            ("todo-owner", ["codex", "gpt-6.1-sol", "medium"]),
            ("responder", ["codex", "gpt-6.3-astra", "high"]),
            ("company-agent", FIRST),
        ],
    );
    insta::assert_snapshot!(tick(&c), @"
    orchestrator: codex gpt-6.1-sol medium, 1 messages
    standing: codex gpt-6.3-astra high, 2 messages
    conversation: codex gpt-6.1-sol high, 1 messages
    the developer's own: codex gpt-own -, 1 messages
    ");
    choose(
        &c.env,
        &[
            ("todo-owner", ["codex", "gpt-6.1-sol", "medium"]),
            ("responder", ["codex", "gpt-6.3-astra", "high"]),
            ("company-agent", ["claude", "claude-opus-5-5", "high"]),
        ],
    );
    insta::assert_snapshot!(tick(&c), @"
    orchestrator: codex gpt-6.1-sol medium, 1 messages
    standing: codex gpt-6.3-astra high, 2 messages
    conversation: claudeAgent claude-opus-5-5 high, 1 messages
    the developer's own: codex gpt-own -, 1 messages
    ");
    insta::assert_snapshot!(asked(&c.runtime).join("\n"), @"
    gpt-6.1-sol set
    gpt-6.3-astra set
    claude-opus-5-5 set
    ");
    // Each change was announced once, however often the runner looked again.
    let announced: Vec<String> = c
        .nats
        .as_ref()
        .unwrap()
        .messages(instrukt_runner::transport::EventScope::Local.stream())
        .iter()
        .map(|event| serde_json::from_slice::<Value>(event).unwrap())
        .filter(|event| event["type"] == "instrukt.agents.reconfigured")
        .map(|event| format!("{} {}", event["subject"].as_str().unwrap(), event["data"]))
        .collect();
    insta::assert_snapshot!(announced.join("\n"), @r#"
    configuration:company/acme/agents/todo-owner {"role":"todo-owner"}
    configuration:agents/todo-owner {"role":"todo-owner"}
    configuration:company/acme/agents/responder {"role":"responder"}
    configuration:agents/responder {"role":"responder"}
    configuration:company/acme/agents/company-agent {"role":"company-agent"}
    configuration:agents/company-agent {"role":"company-agent"}
    "#);
    // New work reaches the standing agent in the conversation it had.
    publish(&c, "second");
    insta::assert_snapshot!(tick(&c), @"
    orchestrator: codex gpt-6.1-sol medium, 1 messages
    standing: codex gpt-6.3-astra high, 3 messages
    conversation: claudeAgent claude-opus-5-5 high, 1 messages
    the developer's own: codex gpt-own -, 1 messages
    ");
}

/// A standing agent at work, its role on [`FIRST`].
fn at_work() -> Responsibility {
    let r = Responsibility::delivery_only();
    choose(&r.computer.env, &[("responder", FIRST)]);
    r.append("initial");
    r.tick();
    r.runtime.consume("s1");
    r
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS33
#[test]
fn a_working_session_moves_to_another_provider_once_its_run_has_ended() {
    let r = at_work();
    choose(&r.computer.env, &[("responder", OTHER)]);
    for _ in 0..3 {
        r.tick();
    }
    // The run goes on undisturbed, and the runtime is asked once during it.
    insta::assert_snapshot!(runs_on(&r.runtime, "s1"), @"codex gpt-6.1-sol high, 1 messages");
    insta::assert_snapshot!(asked(&r.runtime).join("\n"), @"claude-opus-5-5 refused");
    insta::assert_snapshot!(findings(&r).join("\n"), @"runtime `t3` selection change failed: Thread [THREAD] has an active turn. Wait for it to finish, then retry the provider selection change.");
    r.runtime.finish("s1", "completed", "Handled.");
    r.tick();
    insta::assert_snapshot!(runs_on(&r.runtime, "s1"), @"claudeAgent claude-opus-5-5 high, 2 messages");
    insta::assert_snapshot!(asked(&r.runtime).join("\n"), @"
    claude-opus-5-5 refused
    claude-opus-5-5 set
    ");
    assert!(findings(&r).is_empty());
    r.append("next");
    r.tick();
    assert_eq!(r.runtime.threads().len(), 1);
    insta::assert_snapshot!(runs_on(&r.runtime, "s1"), @"claudeAgent claude-opus-5-5 high, 3 messages");
}

#[test]
fn a_newer_change_takes_the_place_of_one_still_waiting() {
    let r = at_work();
    choose(&r.computer.env, &[("responder", OTHER)]);
    r.tick();
    choose(
        &r.computer.env,
        &[("responder", ["claude", "claude-sonnet-5-6", "low"])],
    );
    r.tick();
    r.runtime.finish("s1", "completed", "Handled.");
    r.tick();
    r.tick();
    insta::assert_snapshot!(asked(&r.runtime).join("\n"), @"
    claude-opus-5-5 refused
    claude-sonnet-5-6 refused
    claude-sonnet-5-6 set
    ");
    insta::assert_snapshot!(runs_on(&r.runtime, "s1"), @"claudeAgent claude-sonnet-5-6 low, 2 messages");
}

#[test]
fn a_change_the_session_can_never_take_is_set_aside_with_its_cause() {
    let r = at_work();
    common::t3_readiness::update(&r.computer.env, |snapshot| {
        for provider in snapshot["providers"].as_array_mut().unwrap() {
            provider["models"] = serde_json::json!([{"slug":"gpt-6.3-astra","capabilities":{"optionDescriptors":[]}}, {"slug":"gpt-6.1-sol"}]);
        }
    });
    choose(
        &r.computer.env,
        &[("responder", ["codex", "gpt-6.3-astra", "high"])],
    );
    r.tick();
    r.tick();
    insta::assert_snapshot!(runs_on(&r.runtime, "s1"), @"codex gpt-6.1-sol high, 1 messages");
    assert!(asked(&r.runtime).is_empty());
    insta::assert_snapshot!(findings(&r).join("\n"), @"t3:[THREAD] keeps its selection: T3 model `gpt-6.3-astra` of provider instance `codex` does not accept the options of profile `codex`: unknown option reasoningEffort; supported options: none; change the role candidate's effort or options in agents.yaml");
    // The next change of the role is asked anew.
    choose(
        &r.computer.env,
        &[("responder", ["codex", "gpt-6.1-sol", "low"])],
    );
    r.tick();
    insta::assert_snapshot!(runs_on(&r.runtime, "s1"), @"codex gpt-6.1-sol low, 1 messages");
}

#[test]
fn an_archived_sessions_change_is_dropped_and_its_successor_starts_on_the_new_choice() {
    let r = at_work();
    choose(&r.computer.env, &[("responder", OTHER)]);
    r.tick();
    r.runtime.archive("s1");
    r.tick();
    assert!(findings(&r).is_empty());
    let before = r.runtime.threads();
    r.append("next");
    r.tick();
    let mut started = r.runtime.threads();
    started.retain(|thread| !before.contains(thread));
    insta::assert_snapshot!(started.iter().map(|thread| runs_on(&r.runtime, thread)).collect::<Vec<_>>().join("\n"), @"claudeAgent claude-opus-5-5 high, 1 messages");
    insta::assert_snapshot!(asked(&r.runtime).join("\n"), @"claude-opus-5-5 refused");
}

#[test]
fn the_session_that_keeps_a_task_follows_its_role() {
    let p = Tracked::new(false);
    choose(&p.env, &[("task-preparer", FIRST)]);
    p.tick();
    let (_, preparer) = p.authorized_delegated_task("report", Some("cron:0 9 * * 1"), &[]);
    p.rt.fake()
        .change(&preparer, "providerInstanceId", "codex".into());
    p.rt.fake().change(&preparer, "model", FIRST[1].into());
    choose(&p.env, &[("task-preparer", OTHER)]);
    p.tick();
    p.tick();
    insta::assert_snapshot!(runs_on(p.rt.fake(), &preparer), @"claudeAgent claude-opus-5-5 high, 1 messages");
    // The change is no reason to bring the thread back up.
    assert!(p.rt.fake().settled(&preparer));
}
