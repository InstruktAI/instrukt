//! One agent for a whole channel, through the real runner: colleagues write in
//! the threads of a channel of the Slack stand-in, and the agent's session in
//! the fake T3 host is given what changed there.

use crate::common::clock::OperatorClock;
use crate::fixtures::conversing::{COMPANY, Company, patch_company, wait};

/// Shortly after the stand-in's own message times begin.
const NOW: &str = "2023-11-14T22:30:00Z";

/// A company whose channel C1 has one agent, with `extra` connector fields.
fn with_channel_agent(extra: &str) -> (Company, OperatorClock) {
    let mut c = Company::new(&format!(", channel_agents: [C1]{extra}"));
    let clock = OperatorClock::on(&mut c.env, NOW);
    c.slack.read_back_channels(&["C1"]);
    (c, clock)
}

/// The `n`th input of `session`, once it was delivered.
fn given(c: &Company, session: &str, n: usize) -> String {
    wait("the agent's next message", || {
        c.runtime.message_count(session) > n
    });
    c.input(session, n)
}

/// Where the latest answer was posted.
fn answered_in(c: &Company) -> Option<(String, Option<String>)> {
    let post = c.slack.posts().pop()?;
    Some((post.channel, post.thread))
}

// spec: project/instrukt/spec/feature/company/channel-agent UC-CA1
#[test]
fn the_agent_puts_together_what_was_said_in_different_threads() {
    let (mut c, _clock) = with_channel_agent("");
    c.run();
    let session = c.ask_and_wait_for_session("Good morning.");
    c.finish_turn(&session, 0, "Good morning.");
    c.slack
        .speak("C1", "UANNA", "Who delivers the tiles?", None);
    let own = c.slack.speak("C1", "UBRAM", "About the tiles", None);
    c.slack
        .speak("C1", "UBRAM", "Stone & Co, on Friday.", Some(&own));
    let third = c.slack.speak("C1", "UANNA", "Planning for this week", None);
    c.slack.mention(
        "C1",
        "USTEVEN",
        "<@UAGENT> Do we have the tiles in time?",
        Some(&third),
    );
    insta::assert_snapshot!(given(&c, &session, 1));
    c.finish_turn(&session, 1, "Yes: Stone & Co delivers them on Friday.");
    assert_eq!(answered_in(&c), Some(("C1".to_owned(), Some(third))));
}

// spec: project/instrukt/spec/feature/company/channel-agent UC-CA2
#[test]
fn a_call_gives_what_changed_since_the_last_one_and_the_next_gives_none_of_it_again() {
    let (mut c, mut clock) = with_channel_agent("");
    // Older than the thirty days in which single messages are compared.
    let summer = c
        .slack
        .say_at("1690000000.000100", "C1", "UANNA", "Summer rota", None);
    let last_week = c
        .slack
        .say_at("1699400000.000100", "C1", "UBRAM", "Roof on the Mill", None);
    let number = c.slack.say_at(
        "1699400100.000100",
        "C1",
        "UBRAM",
        "It takes 40 square metres.",
        Some(&last_week),
    );
    let mistake = c
        .slack
        .say_at("1699400200.000100", "C1", "UANNA", "Wrong channel", None);
    c.run();
    // The agent is called in last week's thread, and so knows it.
    c.slack.mention(
        "C1",
        "USTEVEN",
        "<@UAGENT> Is the roof planned?",
        Some(&last_week),
    );
    let session = c.session();
    insta::assert_snapshot!("called-in-the-morning", given(&c, &session, 0));
    c.finish_turn(&session, 0, "Not yet.");

    let late = c
        .slack
        .speak("C1", "UBRAM", "I am away in August.", Some(&summer));
    wait("the late reply's receipt", || {
        c.slack
            .acknowledged()
            .contains(&format!("envelope-message-{late}"))
    });
    // The correction and the removal are made while instrukt is not connected.
    c.stop_runner();
    clock.advance(60);
    c.slack.edit_silently(&number, "It takes 45 square metres.");
    c.slack.remove_silently("C1", &mistake);
    c.slack.say_at(
        "1700004000.000100",
        "C1",
        "USTEVEN",
        "<@UAGENT> How many square metres is the roof?",
        None,
    );
    c.run();
    insta::assert_snapshot!("called-in-the-afternoon", given(&c, &session, 1));
    c.finish_turn(&session, 1, "45 square metres.");

    c.slack.mention_at(
        "1700004100.000100",
        "C1",
        "USTEVEN",
        "<@UAGENT> Thank you.",
        None,
    );
    insta::assert_snapshot!("called-again", given(&c, &session, 2));
    assert_eq!(c.sessions(), [session]);
}

// spec: project/instrukt/spec/feature/company/channel-agent UC-CA3
#[test]
fn each_busy_thread_gives_its_most_recent_messages_and_the_agent_opens_what_it_lacks() {
    let (mut c, _clock) = with_channel_agent(", context_messages: 2");
    c.run();
    let roof = c.slack.speak("C1", "UANNA", "Roof on the Mill", None);
    let boat = c.slack.speak("C1", "UANNA", "The boat", None);
    let quiet = c.slack.speak("C1", "UANNA", "Coffee machine", None);
    c.slack
        .speak("C1", "UBRAM", "It works again.", Some(&quiet));
    let session = c.ask_and_wait_for_session("Good morning.");
    c.finish_turn(&session, 0, "Good morning.");
    for (thread, matter) in [(&roof, "roof"), (&boat, "boat")] {
        for step in ["measured", "ordered", "delivered"] {
            c.slack.speak(
                "C1",
                "UBRAM",
                &format!("The {matter} is {step}."),
                Some(thread),
            );
        }
    }
    c.slack
        .mention("C1", "USTEVEN", "<@UAGENT> Where do we stand?", None);
    insta::assert_snapshot!("called-after-busy-weeks", given(&c, &session, 1));

    let opened = c
        .env
        .instrukt(&c.env.path(""))
        .env("T3CODE_THREAD_ID", c.runtime.native_id(&session))
        .args(["company", "read", "--thread", &roof])
        .assert()
        .success();
    insta::assert_snapshot!(
        "opened-thread",
        String::from_utf8(opened.get_output().stdout.clone()).unwrap()
    );
}

// spec: project/instrukt/spec/feature/company/channel-agent UC-CA4
#[test]
fn a_channel_gets_one_agent_and_gives_each_thread_its_own_again() {
    let mut c = Company::new("");
    let _clock = OperatorClock::on(&mut c.env, NOW);
    c.run();
    let settings = |c: &mut Company, agents: &str| {
        c.stop_runner();
        patch_company(
            &c.env,
            COMPANY,
            &format!("connectors: {{slack: {{channel_agents: {agents}}}}}"),
        );
        c.run();
    };
    // The agent that takes up a message in `thread` of `channel`, or in a
    // direct message without a thread, and answers it there.
    let reached = |c: &mut Company, channel: &str, thread: Option<&str>| {
        let counts = |c: &Company| {
            c.sessions()
                .into_iter()
                .map(|session| (c.runtime.message_count(&session), session))
                .collect::<Vec<_>>()
        };
        let before = counts(c);
        match channel.starts_with('D') {
            true => c.slack.direct(channel, "USTEVEN", "A question."),
            false => c
                .slack
                .mention(channel, "USTEVEN", "<@UAGENT> A question.", thread),
        };
        let mut taken = None;
        wait("an agent to take the message up", || {
            taken = counts(c)
                .into_iter()
                .find(|now| now.0 > 0 && !before.contains(now));
            taken.is_some()
        });
        let (inputs, session) = taken.unwrap();
        c.finish_turn(&session, inputs - 1, "An answer.");
        session
    };
    let first = c.slack.say("C1", "UANNA", "The roof", None);
    let second = c.slack.say("C1", "UANNA", "The boat", None);
    let elsewhere = c.slack.say("C2", "UANNA", "The van", None);
    let roof = reached(&mut c, "C1", Some(&first));
    let van = reached(&mut c, "C2", Some(&elsewhere));
    let private = reached(&mut c, "D1", None);

    settings(&mut c, "[C1]");
    let channel = reached(&mut c, "C1", Some(&first));
    assert!(![&roof, &van, &private].contains(&&channel));
    assert_eq!(reached(&mut c, "C1", Some(&second)), channel);
    assert_eq!(reached(&mut c, "C2", Some(&elsewhere)), van);
    assert_eq!(reached(&mut c, "D1", None), private);

    settings(&mut c, "[]");
    assert_eq!(reached(&mut c, "C1", Some(&first)), roof);
    let boat = reached(&mut c, "C1", Some(&second));
    assert!(![&roof, &van, &private, &channel].contains(&&boat));
}

// spec: project/instrukt/spec/feature/company/channel-agent UC-CA5
#[test]
fn what_was_said_in_a_direct_message_is_not_given_to_the_channels_agent() {
    let (mut c, _clock) = with_channel_agent("");
    c.run();
    c.slack
        .direct("D1", "UANNA", "I am leaving in March, tell nobody.");
    let private = c.session();
    c.finish_turn(&private, 0, "That stays between us.");
    let channel = c.ask_and_wait_for_session("Is Anna still here in April?");
    assert_ne!(channel, private);
    insta::assert_snapshot!(given(&c, &channel, 0));
}
