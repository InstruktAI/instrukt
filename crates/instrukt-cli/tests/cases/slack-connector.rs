//! The Slack connector through the real runner and the Slack stand-in at the
//! network line: an outward Socket Mode connection, what reaches the agent and
//! what accompanies it, and where and how answers are posted.
#![allow(clippy::unwrap_used, reason = "isolated feature scenarios")]

use crate::common::TestEnv;
use crate::fixtures::conversing::{
    Company, company_home, publish_company_procedure_answering, slack_settings, wait,
};
use crate::fixtures::slack::{APP_TOKEN, BOT_TOKEN, Person, Post, Reaction};
use instrukt_company::conversations::{ConnectionState, EDIT_AFTER_ACCEPTANCE, Status, WORKING};
use instrukt_connector_slack::API_URL_SETTING;
use instrukt_core::ids::ProjectSlug;

/// What `instrukt run` says on standard error as it refuses to start. It
/// refuses before it serves anything: a runner that starts instead is
/// stopped once the wait's bound has passed, and the test fails naming the
/// refusal that did not come.
fn refused_at_start(c: &Company) -> String {
    use std::io::Read as _;
    /// The runner this test started; still running when the test fails, it
    /// is killed, and only it.
    struct Started(std::process::Child);
    impl Drop for Started {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    let mut run = Started(
        c.env
            .instrukt_process(c.env.home())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    wait(
        "`instrukt run` to refuse a remote Slack address at its start",
        || run.0.try_wait().unwrap().is_some(),
    );
    assert!(!run.0.wait().unwrap().success());
    let mut stderr = String::new();
    run.0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    stderr
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL1
#[test]
fn addressed_messages_arrive_over_an_outward_connection_and_refused_tokens_stay_visible() {
    let mut c = Company::prepared("");
    company_home(
        &c.env,
        "bravo",
        "xapp-refused",
        "xoxb-refused",
        &slack_settings("{}", ""),
    );
    // Tokens go to Slack's own hosts, or to a stand-in on this computer only.
    let stand_in = c.slack.api_url.clone();
    c.env
        .set_env(API_URL_SETTING, "http://slack.example.com/api");
    insta::assert_snapshot!("remote-slack-address-refused", refused_at_start(&c));
    c.env.set_env(API_URL_SETTING, &stand_in);
    c.run();
    let bravo = ProjectSlug::parse("bravo").unwrap();
    let state = |company: &ProjectSlug| {
        let status: Status = serde_json::from_value(c.status()["conversations"].clone()).unwrap();
        status
            .connectors
            .into_iter()
            .find(|connector| ProjectSlug::parse(&connector.company).as_ref() == Ok(company))
            .map(|connector| connector.state)
    };
    wait("the refused connector's failure", || {
        c.recorded_conversations()
            .connectors
            .iter()
            .any(|connector| {
                connector.company == "bravo" && connector.state == ConnectionState::Failed
            })
    });
    assert_eq!(state(&bravo), Some(ConnectionState::Failed));
    assert_eq!(state(&c.company()), Some(ConnectionState::Connected));
    // A company that declares a connector while the run goes on is not
    // hosted by it, and shows as stopped beside the ones it hosts.
    company_home(
        &c.env,
        "charlie",
        APP_TOKEN,
        BOT_TOKEN,
        &slack_settings("{}", ""),
    );
    let charlie = ProjectSlug::parse("charlie").unwrap();
    assert_eq!(state(&charlie), Some(ConnectionState::Stopped));
    assert_eq!(state(&c.company()), Some(ConnectionState::Connected));
    // Slack's acknowledgements wait for no reading of what accompanies a
    // message: while the first message's read is held, a second message is
    // retained and acknowledged too.
    c.slack.hold_reads();
    c.slack
        .mention("C1", "USTEVEN", "<@UAGENT> Are you there?", None);
    wait("the first acknowledgement", || {
        c.slack.acknowledged().len() == 1
    });
    wait("the first message's held read", || c.slack.held() > 0);
    c.slack.mention("C2", "UANNA", "<@UAGENT> And here?", None);
    wait("the second acknowledgement", || {
        c.slack.acknowledged().len() == 2
    });
    c.slack.release_reads();
    wait("both conversations' sessions", || c.sessions().len() == 2);
    let mut inputs: Vec<String> = c
        .sessions()
        .iter()
        .map(|session| {
            assert_eq!(c.delivered(session, 0).empty, 0);
            c.input(session, 0)
        })
        .collect();
    inputs.sort();
    insta::assert_snapshot!("both-conversations-delivered", inputs.join("\n---\n"));
    // Stopped by a signal, the runner records nothing: no running runner
    // hosts a connector, so each shows as stopped.
    c.kill_runner();
    let status: Status = serde_json::from_value(c.status()["conversations"].clone()).unwrap();
    assert!(!status.connectors.is_empty());
    for connector in status.connectors {
        assert_eq!(connector.state, ConnectionState::Stopped);
    }
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL2
#[test]
fn in_a_channel_only_a_tag_reaches_the_agent_with_discussion_since_last_post_or_tag() {
    let mut c = Company::prepared(", context_messages: 2");
    c.run();
    // Before the tag: a message, Slack's own notice of a person joining, and
    // a message in a form the connector does not know.
    let root = c.slack.say("C1", "UANNA", "Shall we ship on Friday?", None);
    c.slack.notice(
        "C1",
        "channel_join",
        "UBRAM",
        "<@UBRAM> has joined the channel",
        Some(&root),
    );
    c.slack.notice(
        "C1",
        "huddle_thread",
        "UBRAM",
        "A huddle with <@USTEVEN> happened.",
        Some(&root),
    );
    c.slack.mention(
        "C1",
        "USTEVEN",
        "<@UAGENT> What do you think, <@UANNA|anna>? Friday works for me.",
        Some(&root),
    );
    let session = c.session();
    let first = c.delivered(&session, 0);
    assert_eq!(first.accompanying, 2);
    assert!(!first.left_out);
    assert_eq!(first.empty, 0);
    // Speakers by the names Slack shows and mentions written as `@name`.
    insta::assert_snapshot!("first-tag-delivered", c.input(&session, 0));
    c.finish_turn(&session, 0, "Friday works.");
    wait("the answer's post", || !c.slack.posts().is_empty());
    let agreed = c.slack.say("C1", "UANNA", "Agreed.", Some(&root));
    c.slack.say(
        "C1",
        "USTEVEN",
        "Then QA runs on Thursday, <@UBRAM>.",
        Some(&root),
    );
    c.slack.notice(
        "C1",
        "channel_join",
        "UBRAM",
        "<@UBRAM> has joined the channel",
        Some(&root),
    );
    // An edit that adds a tag to a message others have written after starts
    // no turn.
    c.slack
        .edit_into_mention("C1", "UANNA", &agreed, "Agreed, <@UAGENT>.", Some(&root));
    // A tag in a message that carries a file reaches the agent with its text.
    c.slack.mention_with_file(
        "C1",
        "UANNA",
        "<@UAGENT> Anything to add to the attached plan?",
        Some(&root),
    );
    wait("the tagged message", || {
        c.runtime.message_count(&session) == 2
    });
    // The untagged messages, the edited one among them, reached the agent
    // only as what accompanies the tag. Since the receiving session's own
    // answer ("Friday works."), there were two eligible posts, which fit
    // `context_messages: 2` exactly without setting `left_out`, and the
    // receiving session's own answer is absent. The notice after them counts
    // for nothing.
    let delivered = c.delivered(&session, 1);
    assert_eq!(delivered.members, 1);
    assert_eq!(delivered.accompanying, 2);
    assert!(!delivered.left_out);
    assert_eq!(delivered.empty, 0);
    insta::assert_snapshot!("second-tag-delivered", c.input(&session, 1));
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL3
#[test]
fn a_first_tag_brings_the_most_recent_messages_before_it() {
    let mut c = Company::prepared(", context_messages: 2");
    c.run();
    // A tag that starts its thread: the most recent of the channel.
    for user in ["USTEVEN", "UANNA", "UBRAM"] {
        c.slack.say("C1", user, "Earlier talk.", None);
    }
    c.slack
        .mention("C1", "USTEVEN", "<@UAGENT> Can you summarise?", None);
    let first = c.session();
    let delivered = c.delivered(&first, 0);
    assert_eq!(delivered.accompanying, 2);
    assert!(delivered.left_out);
    assert_eq!(delivered.empty, 0);
    insta::assert_snapshot!("first-tag-in-a-channel-delivered", c.input(&first, 0));
    // A first tag inside a long thread: the most recent of that thread.
    let root = c.slack.say("C2", "UBRAM", "A long thread.", None);
    for user in ["UANNA", "UBRAM", "USTEVEN"] {
        c.slack.say("C2", user, "More talk.", Some(&root));
    }
    c.slack
        .mention("C2", "UANNA", "<@UAGENT> Where are we?", Some(&root));
    wait("the second conversation's session", || {
        c.sessions().len() == 2
    });
    let second = c
        .sessions()
        .into_iter()
        .find(|session| *session != first)
        .unwrap();
    let delivered = c.delivered(&second, 0);
    assert_eq!(delivered.accompanying, 2);
    assert!(delivered.left_out);
    assert_eq!(delivered.empty, 0);
    insta::assert_snapshot!("first-tag-in-a-thread-delivered", c.input(&second, 0));

    // The reply event comes first. The root is already visible in Slack, but
    // only its own event should bring the channel history before the root.
    let history = "The channel chose a release date.";
    let channel = "C3";
    for user in ["USTEVEN", "UANNA", "UBRAM"] {
        c.slack.say(channel, user, history, None);
    }
    let late_root = "<@UAGENT> What did the channel decide?";
    let root = c.slack.say(channel, "USTEVEN", late_root, None);
    c.slack
        .mention(channel, "UANNA", "<@UAGENT> Any objections?", Some(&root));
    wait("the late-root conversation starts from the reply", || {
        c.sessions().len() == 3
    });
    let third = c
        .sessions()
        .into_iter()
        .find(|session| *session != first && *session != second)
        .unwrap();
    insta::assert_snapshot!("late-root-reply-delivered", c.input(&third, 0));
    c.finish_turn(&third, 0, "Noted.");
    let conversation = format!("{channel}/{root}");
    wait(
        "the reply has completed before the root event arrives",
        || {
            c.recorded_conversations()
                .conversations
                .iter()
                .all(|row| row.conversation != conversation)
        },
    );
    c.slack
        .notify_mention(&root, channel, "USTEVEN", late_root, None);
    wait("the late root starts its own turn", || {
        c.runtime.message_count(&third) == 2
    });
    let delivered = c.delivered(&third, 1);
    assert_eq!(delivered.accompanying, 2);
    assert!(delivered.left_out);
    insta::assert_snapshot!("late-root-itself-delivered", c.input(&third, 1));

    // When Slack temporarily refuses thread history reads, the addressed reply
    // stays saved, surfaces the provider failure on operator status, and
    // captures fresh context once Slack recovers.
    let channel = "C4";
    let late_root = "<@UAGENT> What needs a decision?";
    let root = c.slack.say(channel, "USTEVEN", late_root, None);
    let intervening = "The team can meet on Friday.";
    c.slack.say(channel, "UBRAM", intervening, Some(&root));
    c.slack.refuse_replies(true);
    c.slack.mention(
        channel,
        "UANNA",
        "<@UAGENT> What should we do?",
        Some(&root),
    );
    let conv_c4 = format!("{channel}/{root}");
    wait("the reply's failed context read surfaces on status", || {
        c.recorded_conversations().conversations.iter().any(|row| {
            row.conversation == conv_c4
                && row
                    .failures
                    .iter()
                    .any(|failure| failure.contains("thread_not_found"))
        })
    });
    assert!(
        c.conversations()
            .conversations
            .iter()
            .any(|row| row.conversation == conv_c4 && !row.failures.is_empty())
    );
    let previous_sessions = c.sessions();
    c.slack.refuse_replies(false);
    wait("the retried reply reaches the agent after recovery", || {
        c.sessions().len() == previous_sessions.len() + 1
    });
    let session = c
        .sessions()
        .into_iter()
        .find(|session| !previous_sessions.contains(session))
        .unwrap();
    let input = c.input(&session, 0);
    insta::assert_snapshot!("recovered-reply-delivered", input);
    assert_eq!(c.delivered(&session, 0).accompanying, 1);
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL4
#[test]
fn every_direct_message_reaches_the_agent_without_a_tag() {
    let mut c = Company::prepared("");
    c.run();
    let channel = "D1";
    let first = c
        .slack
        .direct(channel, "UANNA", "Can you check the invoice?");
    let session = c.session();
    // While the agent works, Slack shows it on the addressed message.
    wait("the status on the direct message", || {
        c.slack.status(channel, &first).as_deref() == Some(WORKING)
    });
    // Written with `/me`.
    let second = c.slack.direct_as(
        channel,
        "UANNA",
        "is waiting for the invoice",
        Some("me_message"),
        false,
    );
    let replies = [
        "The invoice is paid.",
        "Noted.",
        "The receipt matches.",
        "The file is here.",
    ];
    c.finish_turn(&session, 0, replies[0]);
    wait("the second direct message", || {
        c.runtime.message_count(&session) == 2
    });
    wait("the status on the second direct message", || {
        c.slack.status(channel, &second).as_deref() == Some(WORKING)
    });
    wait("the finished message's status cleared", || {
        c.slack.status(channel, &first).is_none()
    });
    // Each later message is written once the answers before it are posted,
    // so what accompanies it is fixed.
    wait("the first answer's post", || c.slack.posts().len() == 1);
    // A file with text, which Slack sends without a subtype, and a file
    // alone, which it sends as `file_share` with no text.
    c.slack
        .direct_as(channel, "UANNA", "Here is the receipt.", None, true);
    c.slack
        .direct_as(channel, "UANNA", "", Some("file_share"), true);
    // The edit of one earlier message and the deletion of another start
    // nothing.
    c.slack
        .edit_direct(channel, "UANNA", &first, "Can you check both invoices?");
    c.slack.delete_direct(channel, &second);
    c.finish_turn(&session, 1, replies[1]);
    wait("the message with a file", || {
        c.runtime.message_count(&session) == 3
    });
    c.finish_turn(&session, 2, replies[2]);
    wait("the message with only a file", || {
        c.runtime.message_count(&session) == 4
    });
    c.finish_turn(&session, 3, replies[3]);
    wait("the answers' posts", || {
        c.slack.posts().len() == replies.len()
    });
    // A message written after the edit and the deletion is the next turn.
    c.slack.direct(channel, "UANNA", "Thanks.");
    wait("the message after the edit and the deletion", || {
        c.runtime.message_count(&session) == 5
    });
    let empty: Vec<usize> = (0..5).map(|n| c.delivered(&session, n).empty).collect();
    assert_eq!(empty, [0, 0, 0, 0, 0]);
    insta::assert_snapshot!(
        "direct-messages-delivered",
        (0..5)
            .map(|n| c.input(&session, n))
            .collect::<Vec<_>>()
            .join("\n---\n")
    );
    let answer = |reply: &str| Post {
        channel: channel.to_owned(),
        thread: None,
        text: None,
        markdown: Some(reply.to_owned()),
    };
    // The edit is answered once the turns before it ended, and the deletion
    // not at all.
    let corrected = Post {
        channel: channel.to_owned(),
        thread: None,
        text: Some(EDIT_AFTER_ACCEPTANCE.to_owned()),
        markdown: None,
    };
    assert_eq!(
        c.slack.posts(),
        replies
            .iter()
            .map(|reply| answer(reply))
            .chain([corrected])
            .collect::<Vec<_>>()
    );
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL5
#[test]
fn the_agents_answer_is_posted_as_markdown_it_wrote_and_a_long_one_in_parts() {
    let mut c = Company::prepared("");
    c.run();
    let channel = "D1";
    c.slack
        .direct(channel, "UANNA", "How do I renew the certificate?");
    let session = c.session();
    // Its leading indentation and final line break are part of what it
    // wrote.
    let formatted = "    certbot renew --dry-run\n\n**Renew it** in three steps:\n\n1. Open [the portal](https://portal.example.com).\n2. Run:\n\n```sh\ncertbot renew\n```\n3. Check the new date.\n";
    c.finish_turn(&session, 0, formatted);
    wait("the formatted answer", || c.slack.posts().len() == 1);
    c.slack.direct(channel, "UANNA", "And the whole log?");
    wait("the second question", || {
        c.runtime.message_count(&session) == 2
    });
    // Longer than Slack takes at once: two line breaks lie in the second half
    // of the first 12,000 characters, and the first part ends after the
    // later one; the remainder follows unchanged, its final line break
    // included.
    let opening = format!("{}\n{}\n", "a".repeat(6_500), "b".repeat(3_000));
    let remainder = format!("{}\n", "c".repeat(7_000));
    c.finish_turn(&session, 1, &format!("{opening}{remainder}"));
    wait("the long answer's parts", || c.slack.posts().len() == 3);
    let answer = |markdown: &str| Post {
        channel: channel.to_owned(),
        thread: None,
        text: None,
        markdown: Some(markdown.to_owned()),
    };
    assert_eq!(
        c.slack.posts(),
        [answer(formatted), answer(&opening), answer(&remainder)]
    );
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL6
#[test]
fn a_member_is_answered_when_slack_cannot_read_the_earlier_messages() {
    use instrukt_company::conversations::{NOTICE, UNAVAILABLE};
    let mut c = Company::prepared("");
    let clock = c.env.path("context-clock");
    std::fs::write(&clock, "2026-11-19T10:00:00Z").unwrap();
    c.env
        .set_env("INSTRUKT_NOW", &format!("@{}", clock.display()));
    c.slack.refuse_replies(true);
    c.run();

    let earlier = "The notes are in the release folder.";
    let thread = c.slack.say("C1", "UANNA", earlier, None);
    c.slack
        .mention("C1", "USTEVEN", "Where are the notes?", Some(&thread));
    wait(
        "the saved question shows the fixed unavailable status",
        || c.slack.status("C1", &thread).as_deref() == Some(UNAVAILABLE),
    );
    let advanced = clock.with_extension("next");
    std::fs::write(&advanced, "2026-11-19T10:03:00Z").unwrap();
    std::fs::rename(advanced, clock).unwrap();
    let notice = format!("<@USTEVEN> {NOTICE}");
    wait("the member sees the saved notice", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.text.as_deref() == Some(notice.as_str()))
    });
    assert_eq!(c.slack.posts().len(), 1);
    assert!(c.sessions().is_empty());

    c.slack.refuse_replies(false);
    let session = c.session();
    insta::assert_snapshot!(
        "saved-question-after-recovery-delivered",
        c.input(&session, 0)
    );
    let answer = "They are in the release folder.";
    c.finish_turn(&session, 0, answer);
    wait("the answer posts in the saved question's thread", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some(answer))
    });
    let posts = c.slack.posts();
    assert_eq!(posts.len(), 2);
    assert!(
        posts
            .iter()
            .all(|post| post.thread.as_deref() == Some(thread.as_str()))
    );
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL7
#[test]
fn two_named_slack_connectors_in_one_company_operate_independently() {
    use crate::fixtures::conversing::{COMPANY, MEMBERS, patch_company};
    let mut c = Company::prepared("");
    let second = c
        .slack
        .register_app("xapp-second-app", "xoxb-second-bot", "UAGENT2", "BAGENT2");
    let here = c.env.path("");
    for (reference, value) in [
        ("SECOND_APP_TOKEN", "xapp-second-app"),
        ("SECOND_BOT_TOKEN", "xoxb-second-bot"),
    ] {
        c.env
            .instrukt(&here)
            .args(["secrets", "set", reference, "--company", COMPANY])
            .write_stdin(value)
            .assert()
            .success();
    }
    patch_company(
        &c.env,
        COMPANY,
        &format!(
            "{{members: {MEMBERS}, connectors: {{slack: {{handle: '@acme', app_token: '${{SLACK_APP_TOKEN}}', bot_token: '${{SLACK_BOT_TOKEN}}'}}, second: {{kind: slack, handle: '@second', app_token: '${{SECOND_APP_TOKEN}}', bot_token: '${{SECOND_BOT_TOKEN}}'}}}}}}"
        ),
    );
    c.run();
    wait("both Slack connectors connect", || {
        c.slack.connections() >= 1 && second.connections() >= 1
    });

    // Rate-limit `users.info` on the primary `slack` connector for 60 seconds.
    // The second Slack app in the same company must NOT be throttled by it.
    c.slack.limit_lookup(60);
    c.slack
        .mention("C1", "USTEVEN", "<@UAGENT> primary question", None);
    wait("primary connector hits its lookup rate limit", || {
        c.slack.lookups() >= 1
    });

    let second_ts = second.mention("C2", "USTEVEN", "<@UAGENT2> secondary question", None);
    let session = c.session();
    insta::assert_snapshot!("second-connector-opening", c.opening(&session));
    c.finish_turn(&session, 0, "Answer from second app.");
    wait("second app posts its answer", || {
        second
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some("Answer from second app."))
    });
    assert!(
        c.slack.posts().is_empty(),
        "primary connector must not have posted while rate-limited: {:?}",
        c.slack.posts()
    );
    assert_eq!(second.posts().len(), 1);
    assert_eq!(second.posts()[0].channel, "C2");
    assert_eq!(
        second.posts()[0].thread.as_deref(),
        Some(second_ts.as_str())
    );

    let db = instrukt_core::state_db::rusqlite::Connection::open(
        c.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let recorded: (String, String) = db
        .query_row(
            "SELECT connector, semantic_key FROM connected_conversations WHERE connector='second'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(recorded.0, "second");
    assert_eq!(
        recorded.1,
        instrukt_company::conversations::key(&c.company(), "second", &format!("C2/{second_ts}"))
    );
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL8
#[test]
fn an_app_missing_file_reading_and_reactions_keeps_serving_and_recovers_after_reinstall() {
    use crate::fixtures::conversing::{TranscriptionStub, patch_global};
    use serde_json::json;

    let mut c = Company::prepared("");
    let stub = TranscriptionStub::start();
    stub.expect_bearer(None);
    stub.expect_model("whisper-1");
    patch_global(
        &c.env,
        &format!(
            "llm: {{transcription: {{url: '{}', model: 'whisper-1'}}}}",
            stub.base_url()
        ),
    );

    // Pre-upgrade Slack installation: all serving scopes except `files:read`
    // and `reactions:write`, and private file downloads redirect to Slack's login page.
    c.slack.scopes(Some(
        "app_mentions:read,chat:write,channels:history,channels:read,groups:history,groups:read,im:history,im:read,users:read,users:read.email",
    ));
    c.slack
        .host_file_redirect("F_DENIED", "https://slack.com/signin");
    c.slack
        .host_file("F_AFTER", "audio/mp4", b"AUDIO-AFTER-REINSTALL".to_vec());

    c.run();

    let connector_status = |c: &Company| {
        c.recorded_conversations()
            .connectors
            .into_iter()
            .find(|entry| entry.company == "acme" && entry.connector == "slack")
    };
    wait(
        "Slack connector stays connected with the missing scopes finding",
        || {
            connector_status(&c).is_some_and(|entry| {
                entry.state == ConnectionState::Connected
                    && entry
                        .failure
                        .as_ref()
                        .and_then(instrukt_company::conversations::FailureStatus::cause)
                        .is_some_and(|finding| !finding.is_empty())
            })
        },
    );
    let degraded_finding = connector_status(&c)
        .and_then(|entry| entry.failure)
        .and_then(|failure| failure.cause().map(str::to_owned))
        .unwrap();
    insta::assert_snapshot!("degraded-scopes-finding", degraded_finding);
    // The operator is shown that finding.
    assert_eq!(
        c.status()["conversations"]["connectors"],
        serde_json::to_value(c.recorded_conversations().connectors).unwrap()
    );

    // Typed messages continue to be answered without interruption.
    let dm = "D80";
    let asked = c
        .slack
        .direct(dm, "USTEVEN", "Is typed chat still working?");
    let session = c.session();
    c.finish_turn(&session, 0, "Yes, typed chat works.");
    wait("typed reply posts while files:read is missing", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some("Yes, typed chat works."))
    });

    // A requested reaction fails and names the missing permission.
    let refused = c
        .react_cmd(&session, &["--message", &asked])
        .assert()
        .failure()
        .get_output()
        .clone();
    assert!(refused.stdout.is_empty() && c.slack.reactions().is_empty());
    insta::assert_snapshot!(
        "reaction-without-scope",
        String::from_utf8_lossy(&refused.stderr)
    );

    // A voice message while `files:read` is missing delivers as untranscribable
    // without calling the transcription endpoint.
    let denied_url = c.slack.file_url("F_DENIED");
    c.slack.direct_with_files(
        dm,
        "USTEVEN",
        "",
        Some("file_share"),
        json!([{
            "id": "F_DENIED",
            "name": "denied.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 128,
            "url_private_download": denied_url,
        }]),
    );
    wait(
        "untranscribable voice message delivers while degraded",
        || c.runtime.message_count(&session) == 2,
    );
    assert_eq!(stub.count(), 0);
    c.finish_turn(&session, 1, "Could not hear that voice note.");
    wait("degraded voice reply posts", || c.slack.posts().len() == 2);

    // Reinstall the Slack app with the manifest's scopes, injecting one transient
    // `auth.test` 503 first so the background re-check proves it survives
    // transient errors, clears the finding on Ready, and keeps the single
    // supervised Socket Mode connection alive without reconnecting.
    let connections_before_recovery = c.slack.connections();
    c.slack.fail_next_auth_test();
    c.slack.scopes(None);
    wait("background re-check survives transient 503", || {
        c.slack.failed_auth_test_calls() >= 1
    });
    wait(
        "background re-check clears the missing scopes finding",
        || {
            connector_status(&c).is_some_and(|entry| {
                entry.state == ConnectionState::Connected && entry.failure.is_none()
            })
        },
    );
    assert!(
        c.conversations()
            .connectors
            .iter()
            .all(|entry| entry.failure.is_none())
    );
    assert_eq!(c.slack.connections(), connections_before_recovery);

    // The same request now places the reaction.
    c.react_cmd(&session, &["--message", &asked])
        .assert()
        .success();
    assert_eq!(
        c.slack.reactions(),
        [Reaction {
            channel: dm.into(),
            message: asked,
            name: "white_check_mark".into(),
        }]
    );

    // A subsequent voice message is downloaded and transcribed normally
    // without sending an Authorization header (no api_key configured).
    stub.push_ok_transcript("Audio works after reinstall.");
    let after_url = c.slack.file_url("F_AFTER");
    c.slack.direct_with_files(
        dm,
        "USTEVEN",
        "",
        Some("file_share"),
        json!([{
            "id": "F_AFTER",
            "name": "after.m4a",
            "subtype": "slack_audio",
            "mimetype": "video/mp4",
            "size": 21,
            "url_private_download": after_url,
        }]),
    );
    wait(
        "voice message transcribes after files:read recovery",
        || c.runtime.message_count(&session) == 3,
    );
    let stt_requests = stub.requests();
    assert_eq!(stt_requests.len(), 1);
    assert_eq!(stt_requests[0].file_bytes, b"AUDIO-AFTER-REINSTALL");
    insta::assert_snapshot!(
        "degraded-files-read-delivered",
        (0..3)
            .map(|n| c.input(&session, n))
            .collect::<Vec<_>>()
            .join("\n---\n")
    );
    // The recovered clip is the first one that can produce a transcript.
    let posts = c.slack.raw_posts();
    assert_eq!(posts.len(), 3);
    assert_eq!(posts[2]["channel"], dm);
    assert_eq!(
        posts[2]["metadata"]["event_type"],
        "instrukt_voice_transcript"
    );
    assert_eq!(
        posts[2]["blocks"][0]["elements"][1]["elements"][0]["text"],
        "Audio works after reinstall."
    );
    c.finish_turn(&session, 2, "Loud and clear.");
    wait("recovered voice reply posts", || c.slack.posts().len() == 4);
    assert_eq!(
        c.slack.posts()[3].markdown.as_deref(),
        Some("Loud and clear.")
    );
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL9
#[test]
fn a_full_member_joining_the_workspace_sets_the_agent_to_work_once_and_a_guest_does_not() {
    let mut c = Company::without_procedure(TestEnv::new(), "", "", "");
    publish_company_procedure_answering(
        &c.env,
        "subscriptions:\n  - company.member_joined\nsubscription_home: company\nsubscription_attendance: unattended\ninterruptible: false\n",
    );
    c.slack.add_person(Person::member(
        "UNEW",
        "Noor",
        "Noor Example",
        "noor@example.com",
    ));
    c.run();
    c.wait_for_subscriptions();
    c.slack.join("guest-joins", "USTRANGER");
    c.slack.join("noor-joins", "UNEW");
    c.slack.join("noor-joins-again", "UNEW");
    // The join after them all: once it reached the agent, whatever the
    // earlier notices would start has reached it too.
    c.slack.join("anna-joins", "UANNA");
    wait("every notice's acknowledgement", || {
        c.slack.acknowledged().len() == 4
    });
    let session = c.session();
    let received = || {
        (0..c.runtime.message_count(&session))
            .map(|n| c.runtime.message(&session, n))
            .collect::<Vec<_>>()
            .join("\n")
    };
    wait("the first join's delivery", || received().contains("UNEW"));
    if !received().contains("UANNA") {
        c.runtime.set_status(&session, "idle");
    }
    wait("the last join's delivery", || received().contains("UANNA"));
    assert_eq!(c.sessions().len(), 1);
    let delivered = received();
    assert_eq!(
        delivered.matches("\"member\":\"UNEW\"").count(),
        1,
        "{delivered}"
    );
    assert!(!delivered.contains("USTRANGER"), "{delivered}");
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL10
#[test]
fn a_tag_added_to_the_last_reply_of_a_thread_reaches_the_agent_while_the_channel_moves_on() {
    let mut c = Company::prepared("");
    c.run();
    let channel = "C1";
    let root = c
        .slack
        .say(channel, "USTEVEN", "Is the release ready?", None);
    let other = c.slack.say(channel, "UBRAM", "Who has lunch duty?", None);
    let reply = c.slack.say(
        channel,
        "UANNA",
        "Can someone check the release notes?",
        Some(&root),
    );
    c.slack
        .say(channel, "USTEVEN", "I had it last week.", Some(&other));
    c.slack.say(channel, "UBRAM", "The lift is fixed.", None);
    c.slack.edit_into_mention(
        channel,
        "UANNA",
        &reply,
        "<@UAGENT> Can you check the release notes?",
        Some(&root),
    );
    let session = c.session();
    insta::assert_snapshot!("edited-reply-delivered", c.input(&session, 0));
    c.finish_turn(&session, 0, "They are complete.");
    wait("the answer's post", || !c.slack.posts().is_empty());
    assert_eq!(
        c.slack.posts(),
        [Post {
            channel: channel.to_owned(),
            thread: Some(root),
            text: None,
            markdown: Some("They are complete.".to_owned()),
        }]
    );
}

// spec: project/instrukt/spec/feature/company/slack-connector UC-SL11
#[cfg(target_os = "macos")]
#[test]
fn a_member_is_answered_while_macos_cannot_list_the_certificates_it_trusts() {
    let mut c = Company::prepared("");
    // Only a listing of the trusted certificates reads this file on macOS.
    let missing = c.env.path("no-such-certificates.pem");
    c.env
        .set_env("SSL_CERT_FILE", &missing.display().to_string());
    c.run();
    c.slack.direct("D1", "UANNA", "Are you there?");
    let session = c.session();
    let answer = "Yes, I am here.";
    c.finish_turn(&session, 0, answer);
    wait("the member's answer", || {
        c.slack
            .posts()
            .iter()
            .any(|post| post.markdown.as_deref() == Some(answer))
    });
}
