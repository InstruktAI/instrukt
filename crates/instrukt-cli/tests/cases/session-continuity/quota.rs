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
const LAST: [&str; 3] = ["claude", "claude-sonnet-5-6", "low"];

/// When the quota is back, for the clock [`at_work`] sets.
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

/// A standing agent at work on the first of its role's `choices`. The
/// runner's clock stands still: no minute passes unless a test says so.
fn at_work(choices: &[[&str; 3]]) -> (Responsibility, OperatorClock) {
    let mut r = Responsibility::delivery_only();
    let clock = OperatorClock::on(&mut r.computer.env, "2026-11-06T10:05:00Z");
    choose(&r.computer.env, &["responder"], choices);
    r.append("initial");
    r.tick();
    r.runtime.consume("s1");
    (r, clock)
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

#[test]
fn a_session_goes_on_again_when_its_next_choice_runs_out_as_well() {
    let (r, _clock) = at_work(&[FIRST, OTHER, LAST]);
    let _running = Running::start(&r.computer);
    until(|| r.runtime.watched());
    r.runtime.run_out("s1", Some(IN_AN_HOUR));
    until(|| r.runtime.model("s1") == OTHER[1]);
    r.runtime.run_out("s1", Some(IN_AN_HOUR));
    until(|| r.runtime.continuations().len() == 2);
    insta::assert_snapshot!(continued(&r.runtime), @r"
    run 1 on claude-opus-5-5 taken
    run 3 on claude-sonnet-5-6 taken
    ");
}

#[test]
fn a_runner_that_only_wakes_by_the_minute_has_the_work_go_on_in_its_next_wake() {
    let (r, mut clock) = at_work(&[FIRST, OTHER]);
    r.runtime.run_out("s1", Some(IN_AN_HOUR));
    clock.advance(1);
    r.tick();
    insta::assert_snapshot!(continued(&r.runtime), @"run 1 on claude-opus-5-5 taken");
}

#[test]
fn an_event_whose_continued_run_is_interrupted_is_handed_over_again() {
    let (r, mut clock) = at_work(&[FIRST, OTHER]);
    r.runtime.run_out("s1", Some(IN_AN_HOUR));
    clock.advance(1);
    r.tick();
    r.runtime.set_status("s1", "interrupted");
    clock.advance(1);
    r.tick();
    insta::assert_snapshot!(continued(&r.runtime), @"run 1 on claude-opus-5-5 taken");
    assert_eq!(r.runtime.runs("s1"), 3);
    assert_eq!(r.runtime.message("s1", 2), r.runtime.message("s1", 0));
}

#[test]
fn with_no_choice_left_the_session_waits_and_goes_on_before_what_was_sent_meanwhile() {
    let (r, mut clock) = at_work(&[FIRST]);
    r.runtime.run_out("s1", Some(IN_AN_HOUR));
    clock.advance(1);
    r.tick();
    r.append("meanwhile");
    clock.advance(1);
    r.tick();
    assert_eq!(continued(&r.runtime), "");
    assert_eq!(r.runtime.message_count("s1"), 1);
    clock.advance(60);
    r.tick();
    r.runtime.consume("s1");
    clock.advance(1);
    r.tick();
    insta::assert_snapshot!(continued(&r.runtime), @"run 1 on gpt-6.1-sol taken");
    assert!(r.runtime.message("s1", 2).contains("event:meanwhile"));
}

/// A todo's orchestrator whose run ended on the quota of the first of its
/// role's `choices`, and its thread.
fn orchestrator_run_out(choices: &[[&str; 3]]) -> (Tracked, OperatorClock, String) {
    let mut p = Tracked::new(true);
    let clock = OperatorClock::on(&mut p.env, "2026-11-06T10:05:00Z");
    choose(&p.env, &["todo-owner"], choices);
    change(&p, "parser");
    p.tick();
    let owner = p.rt.fake().threads().remove(0);
    p.rt.fake().consume(&owner);
    p.rt.fake().run_out(&owner, Some(IN_AN_HOUR));
    (p, clock, owner)
}

#[test]
fn a_todos_orchestrator_goes_on_without_being_told_to_recover() {
    let (p, mut clock, owner) = orchestrator_run_out(&[FIRST, OTHER]);
    for _ in 0..3 {
        clock.advance(1);
        p.tick();
    }
    insta::assert_snapshot!(continued(p.rt.fake()), @"run 1 on claude-opus-5-5 taken");
    assert_eq!(p.rt.fake().runs(&owner), 2);
}

#[test]
fn a_todos_orchestrator_that_waited_for_its_quota_goes_on_without_being_told_to_recover() {
    let (p, mut clock, owner) = orchestrator_run_out(&[FIRST]);
    clock.advance(1);
    p.tick();
    assert_eq!(continued(p.rt.fake()), "");
    for minutes in [60, 1, 1] {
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

#[test]
fn a_members_turn_is_left_to_its_own_delivery_when_the_roles_choices_change() {
    let env = TestEnv::new();
    choose(&env, &["company-agent"], &[FIRST]);
    let mut c = Company::on(env, "", "", "");
    c.run();
    c.slack.direct("D30", "USTEVEN", "Is the report ready?");
    let session = c.session();
    c.runtime.consume(&session);
    wait("the turn's run", || !turn(&c, "observed_run_id").is_empty());
    c.stop_runner();
    c.runtime.run_out(&session, Some("2099-01-01T00:00:00Z"));
    let tick = |c: &Company| {
        c.env.run(c.env.home(), ["tick"]).success();
        c.env.run(c.env.home(), ["tick"]).success();
    };
    tick(&c);
    choose(&c.env, &["company-agent"], &[OTHER]);
    tick(&c);
    assert_eq!(c.runtime.model(&session), OTHER[1]);
    assert_eq!(continued(&c.runtime), "");
}
