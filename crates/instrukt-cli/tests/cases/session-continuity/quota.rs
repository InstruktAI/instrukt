//! What the running sessions do when an account they run on is out of quota.
use crate::common::clock::OperatorClock;
use crate::common::{self, TestEnv};
use crate::fixtures::conversing::{Company, wait};
use crate::fixtures::event_transport::{Running, until};
use crate::fixtures::flavor::{Tracked, change};
use crate::fixtures::runtime::FakeT3;
use crate::procedure_event_delivery::Responsibility;

const FIRST: [&str; 3] = ["codex", "gpt-6.1-sol", "high"];
const OTHER: [&str; 3] = ["claude", "claude-opus-5-5", "high"];

/// When the quota is back.
const IN_AN_HOUR: &str = "2026-11-06T11:05:00Z";

/// Gives each role the same `choices` in order, as `profile`, `model`,
/// `effort`.
fn choose(env: &TestEnv, roles: &[&str], choices: &[[&str; 3]]) {
    let choices: Vec<String> = choices
        .iter()
        .map(|[profile, model, effort]| {
            format!("{{profile: {profile}, model: {model}, effort: {effort}}}")
        })
        .collect();
    let roles: Vec<String> = roles
        .iter()
        .map(|role| format!("{role}: {{candidates: [{}]}}", choices.join(", ")))
        .collect();
    common::agent_profiles(env, &format!("roles: {{{}}}", roles.join(", ")));
}

/// The continuations the runtime was asked for: of which of the thread's
/// runs, on what, and whether it took it.
fn continued(runtime: &FakeT3) -> String {
    runtime
        .continuations()
        .iter()
        .map(|asked| {
            format!(
                "run {} on {} {}",
                asked["run"].as_str().unwrap().rsplit(':').next().unwrap(),
                asked["selection"]["model"].as_str().unwrap(),
                if asked["refused"] == true {
                    "refused"
                } else {
                    "taken"
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// spec: project/instrukt/spec/feature/runner/session-continuity UC-SS34
#[test]
fn the_work_goes_on_on_the_next_choice_when_an_account_runs_out() {
    let mut r = Responsibility::beside_a_watcher();
    let mut clock = OperatorClock::on(&mut r.computer.env, "2026-11-06T10:05:00Z");
    choose(&r.computer.env, &["responder", "watcher"], &[FIRST, OTHER]);
    r.append("initial");
    r.tick();
    let threads = r.runtime.threads();
    assert_eq!(threads.len(), 2);
    let (other, working): (Vec<_>, Vec<_>) = threads
        .into_iter()
        .partition(|thread| r.runtime.key(thread).contains("watch"));
    let (other, working) = (other[0].as_str(), working[0].as_str());
    for thread in [working, other] {
        r.runtime.consume(thread);
    }
    r.runtime.finish(other, "completed", "Handled.");
    let both = || {
        format!(
            "working: {}, {} runs\nother: {}, {} runs",
            r.runtime.model(working),
            r.runtime.runs(working),
            r.runtime.model(other),
            r.runtime.runs(other)
        )
    };
    insta::assert_snapshot!(both(), @r"
    working: gpt-6.1-sol, 1 runs
    other: gpt-6.1-sol, 1 runs
    ");

    let _running = Running::start(&r.computer);
    until(|| r.runtime.watched());
    r.runtime.run_out(working, Some(IN_AN_HOUR));
    until(|| {
        [working, other]
            .iter()
            .all(|t| r.runtime.model(t) == OTHER[1])
    });
    insta::assert_snapshot!(continued(&r.runtime), @"run 1 on claude-opus-5-5 taken");
    insta::assert_snapshot!(both(), @r"
    working: claude-opus-5-5, 2 runs
    other: claude-opus-5-5, 1 runs
    ");

    r.runtime.finish(working, "completed", "Handled.");
    clock.advance(61);
    until(|| {
        [working, other]
            .iter()
            .all(|t| r.runtime.model(t) == FIRST[1])
    });
    insta::assert_snapshot!(both(), @r"
    working: gpt-6.1-sol, 2 runs
    other: gpt-6.1-sol, 1 runs
    ");
    assert_eq!(r.runtime.threads().len(), 2);
}

/// Without a running service, by wakes alone: the work record, the watch over
/// executions and the quota of the account agree on whose turn it is.
#[test]
fn a_todos_orchestrator_that_waited_for_its_quota_goes_on_without_being_told_to_recover() {
    let mut p = Tracked::new(true);
    let mut clock = OperatorClock::on(&mut p.env, "2026-11-06T10:05:00Z");
    choose(&p.env, &["todo-owner"], &[FIRST]);
    change(&p, "parser");
    p.tick();
    let owner = p.rt.fake().threads().remove(0);
    p.rt.fake().consume(&owner);
    p.rt.fake().run_out(&owner, Some(IN_AN_HOUR));
    clock.advance(1);
    p.tick();
    assert_eq!(continued(p.rt.fake()), "");
    for minutes in [60, 1] {
        clock.advance(minutes);
        p.tick();
    }
    insta::assert_snapshot!(continued(p.rt.fake()), @"run 1 on gpt-6.1-sol taken");
    assert_eq!(p.rt.fake().runs(&owner), 2);
}

/// `what` the company recorded of its one conversation turn, empty before.
fn turn(c: &Company, what: &str) -> String {
    instrukt_core::state_db::rusqlite::Connection::open(
        c.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap()
    .query_row(
        &format!("SELECT coalesce(max({what}),'') FROM conversation_turns"),
        [],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn a_members_question_is_answered_on_the_next_choice_as_the_same_turn() {
    let env = TestEnv::new();
    choose(&env, &["company-agent"], &[FIRST, OTHER]);
    let mut c = Company::on(env, "", "", "");
    c.run();
    c.slack.direct("D30", "USTEVEN", "Is the report ready?");
    let session = c.session();
    c.runtime.consume(&session);
    c.runtime.run_out(&session, Some("2099-01-01T00:00:00Z"));
    wait("the turn to go on", || c.runtime.runs(&session) == 2);
    // The one who asked is still the one this turn answers.
    c.reply(&session, None, "It is ready.");
    c.runtime.finish(&session, "completed", "Done.");
    let attempt = || turn(&c, "attempt_status || ', ' || retry_count || ' retries'");
    wait("the turn to be settled", || {
        attempt().starts_with("settled")
    });
    insta::assert_snapshot!(attempt(), @"settled, 0 retries");
    insta::assert_snapshot!(continued(&c.runtime), @"run 1 on claude-opus-5-5 taken");
    insta::assert_snapshot!(c.answer_bodies().join("\n"), @"It is ready.");
    assert_eq!(c.runtime.runs(&session), 2);
}
