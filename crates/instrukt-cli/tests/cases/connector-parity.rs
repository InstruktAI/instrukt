//! Focused behavioral parity tests across both internal company messaging
//! connectors (`slack` and `teams`) through the real compiled `instrukt`
//! binary, isolated homes, ephemeral NATS, and controlled loopback provider
//! fixtures (`FakeSlack`, `FakeTeams`, `FakeT3`, `FakeMcp`, `FakeOAuthMcp`).
//!
//! Each test covers one distinct behavioral path not already proven by the
//! existing bound UC-CV31 (native scheduling and Teams unsupported refusal) and
//! UC-CV34 (Slack automated-turn company credential / `--operator` isolation)
//! scenario tests in `cases/conversations.rs`.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::anyhow;
use instrukt_company::conversations::NOTICE;
use serde_json::{Value, json};

use crate::common;
use crate::fixtures::conversing::{COMPANY, Company, patch_company, wait, wait_for_binding};
use crate::fixtures::mcp::{FakeMcp, FakeOAuthMcp, OAuthMcpOptions};
use crate::fixtures::teams::{
    APP_ID, ChannelThread, TeamChannel, TeamsCompany, USER_ADA_ID, USER_BOB_ID, channel_activity,
    group_chat_activity, personal_activity, wait_condition,
};

const ADA_ERP: &str = "ada-erp-login";
const ACME_ERP: &str = "acme-erp-login";
const OPERATOR_HOSTING: &str = "operator-hosting-login";

fn set_secret(env: &common::TestEnv, scope: Option<&str>, name: &str, value: &str) {
    let mut cmd = env.instrukt(env.home());
    cmd.args(["secrets", "set", name]);
    if let Some(company) = scope {
        cmd.args(["--company", company]);
    }
    cmd.write_stdin(value).assert().success();
}

fn scheduled_author(task_id: &str) -> Value {
    json!({
        "createdBy": "user",
        "creationSource": "web",
        "scheduledTaskId": task_id,
    })
}

fn run_in_session(
    env: &common::TestEnv,
    native_id: &str,
    args: &[&str],
) -> assert_cmd::assert::Assert {
    env.instrukt(env.home())
        .env("T3CODE_THREAD_ID", native_id)
        .args(args)
        .assert()
}

/// Start a Slack company with an answered DM binding for Steven ready for an
/// unattended scheduled wakeup turn.
fn slack_dm_after_settled_turn() -> (Company, String, String) {
    let mut c = Company::on(common::TestEnv::new(), ", history: false", "", "");
    c.slack.set_admin("USTEVEN", true);
    c.slack.set_dm_channel("USTEVEN", "D_STEVEN");
    c.run();
    c.slack.direct("D_STEVEN", "USTEVEN", "Remind me later.");
    let session = c.session();
    wait_for_binding(&c.env, &session);
    let native = c.runtime.native_id(&session);
    c.reply(&session, None, "I will remind you.");
    c.runtime.set_status(&session, "idle");
    c.runtime.records(
        &session,
        "Scheduled reminder for steven@example.com.",
        &scheduled_author("reminder-dm-1"),
    );
    (c, session, native)
}

/// Start a Slack company with an answered `#ops` channel-thread binding ready
/// for an unattended scheduled wakeup turn.
fn slack_channel_thread_after_settled_turn() -> (Company, String, String, String) {
    let mut c = Company::on(common::TestEnv::new(), ", history: false", "", "");
    c.slack.add_channel("C_OPS", "ops", false, false, true);
    c.run();
    let root = c
        .slack
        .mention("C_OPS", "USTEVEN", "<@UAGENT> Watch #ops", None);
    let session = c.session();
    wait_for_binding(&c.env, &session);
    let native = c.runtime.native_id(&session);
    c.reply(&session, None, "Watching #ops.");
    c.runtime.set_status(&session, "idle");
    c.runtime.records(
        &session,
        "Scheduled #ops thread update.",
        &scheduled_author("reminder-chan-1"),
    );
    (c, session, native, root)
}

/// Start a Teams company with an answered personal-chat binding for Ada ready
/// for an unattended scheduled wakeup turn.
fn teams_personal_after_settled_turn(
    personal_conv: &str,
) -> anyhow::Result<(TeamsCompany, String, String)> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    c.teams.install_for(USER_ADA_ID, personal_conv);
    let before = c.runtime.threads();
    let ask = personal_activity(
        "parity-pm-settled-1",
        personal_conv,
        USER_ADA_ID,
        "Ada Example",
        "Remind me tomorrow morning.",
    );
    assert_eq!(c.deliver_activity(&ask, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    wait_for_binding(&c.env, &session);
    let native = c.runtime.native_id(&session);
    c.reply_via_cli(&session, "Scheduled via runtime.")?;
    let _ = c.wait_for_posts(1)?;
    c.runtime.records(
        &session,
        "Scheduled reminder for ada@example.com.",
        &scheduled_author("teams-reminder-1"),
    );
    Ok((c, session, native))
}

#[test]
fn slack_unattended_reply_delivers_across_recurrence_and_restart() -> anyhow::Result<()> {
    let (mut c, session, native) = slack_dm_after_settled_turn();

    // Unattended turn carries no addressed administrator speaker.
    let posts_before = c.slack.posts().len();
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--thread-link", "--text", "Link?"],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);

    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "First scheduled check-in."],
    )
    .success();
    let posts = c.slack.posts();
    assert_eq!(posts.len(), posts_before + 1);
    let first = posts.last().ok_or_else(|| anyhow!("missing Slack post"))?;
    assert_eq!(first.channel, "D_STEVEN");
    assert_eq!(first.markdown.as_deref(), Some("First scheduled check-in."));

    // Recurrence across a runner restart preserves the exact destination.
    c.kill_runner();
    c.run();
    c.runtime.set_status(&session, "idle");
    c.runtime.records(
        &session,
        "Scheduled reminder recurrence for steven@example.com.",
        &scheduled_author("reminder-dm-1"),
    );
    let posts_before = c.slack.posts().len();
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Second scheduled check-in."],
    )
    .success();
    let posts = c.slack.posts();
    assert_eq!(posts.len(), posts_before + 1);
    assert_eq!(
        posts
            .last()
            .ok_or_else(|| anyhow!("missing Slack post after restart"))?
            .channel,
        "D_STEVEN"
    );
    Ok(())
}

#[test]
fn slack_unattended_reply_refuses_revoked_dm_member() -> anyhow::Result<()> {
    let (c, _session, native) = slack_dm_after_settled_turn();
    let posts_before = c.slack.posts().len();

    c.slack.change("USTEVEN", |p| p.guest = true);
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Should not reach guest."],
    )
    .failure();
    run_in_session(
        &c.env,
        &native,
        &[
            "company",
            "message",
            "--to",
            "steven@example.com",
            "--text",
            "Should not reach guest.",
        ],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);

    c.slack.change("USTEVEN", |p| {
        p.guest = false;
        p.deleted = true;
    });
    run_in_session(
        &c.env,
        &native,
        &[
            "company",
            "reply",
            "--text",
            "Should not reach deactivated member.",
        ],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);
    Ok(())
}

#[test]
fn slack_unattended_reply_refuses_archived_or_unjoined_channel() -> anyhow::Result<()> {
    let (c, _session, native, root) = slack_channel_thread_after_settled_turn();
    let posts_before = c.slack.posts().len();

    c.slack.change_channel("C_OPS", |ch| ch.is_archived = true);
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Archived channel post."],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);

    c.slack.change_channel("C_OPS", |ch| {
        ch.is_archived = false;
        ch.is_member = false;
    });
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Removed bot post."],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);

    c.slack.change_channel("C_OPS", |ch| ch.is_member = true);
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Channel restored post."],
    )
    .success();
    let last = c
        .slack
        .posts()
        .pop()
        .ok_or_else(|| anyhow!("missing restored channel post"))?;
    assert_eq!(last.channel, "C_OPS");
    assert_eq!(last.thread.as_deref(), Some(root.as_str()));
    Ok(())
}

#[test]
fn slack_unattended_reply_refuses_deleted_or_tombstoned_thread_root() -> anyhow::Result<()> {
    let (c, _session, native, root) = slack_channel_thread_after_settled_turn();
    let posts_before = c.slack.posts().len();

    // Tombstoned thread root (deleted with replies remaining) fails closed.
    c.slack.tombstone_message(&root);
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Tombstoned thread post."],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);

    // Completely deleted thread root fails closed with zero posts.
    c.slack.delete_message(&root);
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Deleted thread post."],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);
    Ok(())
}

#[test]
fn teams_unattended_reply_uses_company_credentials_and_survives_restart() -> anyhow::Result<()> {
    let erp = FakeMcp::start("erp", &[(ADA_ERP, "ada"), (ACME_ERP, "acme")]);
    let hosting = FakeMcp::start("hosting", &[(OPERATOR_HOSTING, "operator")]);
    let mut c = TeamsCompany::start(false)?;
    set_secret(&c.env, None, "OPERATOR_HOSTING", OPERATOR_HOSTING);
    set_secret(&c.env, Some(COMPANY), "ADA_ERP", ADA_ERP);
    set_secret(&c.env, Some(COMPANY), "ACME_ERP", ACME_ERP);
    let global_cfg_path = c.home().global_config();
    let mut global_cfg = std::fs::read_to_string(&global_cfg_path)?;
    global_cfg.push_str(&format!(
        "mcp:\n  hosting:\n    url: '{}'\n    description: Host ops\n    login: '${{OPERATOR_HOSTING}}'\n",
        hosting.url
    ));
    std::fs::write(&global_cfg_path, global_cfg)?;
    patch_company(
        &c.env,
        COMPANY,
        &format!(
            "members:\n  ada: {{name: Ada Example, email: ada@example.com, credentials: {{erpnext: '${{ADA_ERP}}'}}}}\nmcp:\n  erpnext: {{url: '{}', description: Company ERP, credential: erpnext, login: '${{ACME_ERP}}'}}\n",
            erp.url
        ),
    );

    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let personal_conv = "a:1personal-ada-cred";
    c.teams.install_for(USER_ADA_ID, personal_conv);
    let before = c.runtime.threads();
    let ask = personal_activity(
        "parity-pm-cred-1",
        personal_conv,
        USER_ADA_ID,
        "Ada Example",
        "Remind me tomorrow morning.",
    );
    assert_eq!(c.deliver_activity(&ask, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    wait_for_binding(&c.env, &session);
    let native = c.runtime.native_id(&session);

    // Interactive personal turn uses Ada's personal login.
    let erp_before = erp.received().len();
    run_in_session(
        &c.env,
        &native,
        &["mcp", "call", "erpnext", "whoami", "--json", "{}"],
    )
    .success();
    assert_eq!(
        erp.received()[erp_before].authorization.as_deref(),
        Some(ADA_ERP)
    );
    c.reply_via_cli(&session, "Scheduled via runtime.")?;
    let _ = c.wait_for_posts(1)?;

    // Unattended scheduled wakeup uses company credential, refuses --operator
    // and --thread-link, and preserves native personal Markdown rendering.
    c.runtime.records(
        &session,
        "Scheduled reminder for ada@example.com.",
        &scheduled_author("teams-reminder-1"),
    );
    let erp_before = erp.received().len();
    run_in_session(
        &c.env,
        &native,
        &["mcp", "call", "erpnext", "whoami", "--json", "{}"],
    )
    .success();
    assert_eq!(
        erp.received()[erp_before].authorization.as_deref(),
        Some(ACME_ERP),
        "Teams unattended wakeup must use company credential, never member personal login"
    );
    run_in_session(&c.env, &native, &["mcp", "--operator", "list"]).failure();
    assert!(hosting.received().is_empty());

    let posts_before = c.teams.posts().len();
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--thread-link", "--text", "Link?"],
    )
    .failure();
    assert_eq!(c.teams.posts().len(), posts_before);

    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Morning **reminder**."],
    )
    .success();
    let posts = c.teams.posts();
    assert_eq!(posts.len(), posts_before + 1);
    let sent = posts.last().ok_or_else(|| anyhow!("missing Teams post"))?;
    assert_eq!(sent.conversation_id, personal_conv);
    assert_eq!(sent.text.as_deref(), Some("Morning **reminder**."));
    assert!(
        sent.card_body_text.is_none(),
        "unattended Teams personal reply must preserve native PersonalText Markdown rendering"
    );

    // Restart with the same registration preserves the exact destination.
    c.restart_processes()?;
    c.runtime.set_status(&session, "idle");
    c.runtime.records(
        &session,
        "Scheduled reminder recurrence after restart.",
        &scheduled_author("teams-reminder-1"),
    );
    let posts_before = c.teams.posts().len();
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "After restart reminder."],
    )
    .success();
    let posts = c.teams.posts();
    assert_eq!(posts.len(), posts_before + 1);
    assert_eq!(
        posts
            .last()
            .ok_or_else(|| anyhow!("missing Teams post after restart"))?
            .conversation_id,
        personal_conv
    );
    Ok(())
}

#[test]
fn teams_unattended_reply_refuses_revoked_personal_standing_and_graph_outage() -> anyhow::Result<()>
{
    let personal_conv = "a:1personal-ada-revoke";
    let (c, _session, native) = teams_personal_after_settled_turn(personal_conv)?;
    let posts_before = c.teams.posts().len();

    c.teams.set_user_disabled(USER_ADA_ID, true);
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Disabled."],
    )
    .failure();
    run_in_session(
        &c.env,
        &native,
        &[
            "company",
            "message",
            "--to",
            "ada@example.com",
            "--text",
            "Disabled.",
        ],
    )
    .failure();
    assert_eq!(c.teams.posts().len(), posts_before);

    c.teams.set_user_disabled(USER_ADA_ID, false);
    c.teams.set_user_guest(USER_ADA_ID, true);
    run_in_session(&c.env, &native, &["company", "reply", "--text", "Guest."]).failure();
    assert_eq!(c.teams.posts().len(), posts_before);

    c.teams.set_user_guest(USER_ADA_ID, false);
    c.teams.uninstall_for(USER_ADA_ID);
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Uninstalled."],
    )
    .failure();
    assert_eq!(c.teams.posts().len(), posts_before);

    c.teams.install_for(USER_ADA_ID, personal_conv);
    c.teams.set_graph_unavailable(true);
    run_in_session(
        &c.env,
        &native,
        &["company", "reply", "--text", "Graph down."],
    )
    .failure();
    assert_eq!(c.teams.posts().len(), posts_before);
    Ok(())
}

#[test]
fn teams_unattended_reply_refuses_removed_group_chat() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let group_id = "19:group-sched@thread.v2";
    let grp_msg_id = "parity-grp-sched-1";
    c.teams
        .set_chat_members(group_id, vec![USER_ADA_ID, USER_BOB_ID]);
    c.teams.set_chat_messages(
        group_id,
        vec![json!({
            "id": grp_msg_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:10:00Z",
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> schedule group check</p>" },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        })],
    );
    let before = c.runtime.threads();
    let group_ask = group_chat_activity(
        grp_msg_id,
        group_id,
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> schedule group check",
        true,
    );
    assert_eq!(c.deliver_activity(&group_ask, Some(&jwt))?, 200);
    let group_session = c.wait_for_session(&before)?;
    wait_for_binding(&c.env, &group_session);
    let group_native = c.runtime.native_id(&group_session);
    c.reply_via_cli(&group_session, "Group scheduled.")?;
    c.runtime.records(
        &group_session,
        "Scheduled group check.",
        &scheduled_author("teams-group-1"),
    );

    c.teams.set_chat_access_forbidden(group_id, true);
    let posts_before = c.teams.posts().len();
    run_in_session(
        &c.env,
        &group_native,
        &["company", "reply", "--text", "Removed from group."],
    )
    .failure();
    assert_eq!(c.teams.posts().len(), posts_before);
    Ok(())
}

#[test]
fn teams_unattended_reply_refuses_deleted_channel_thread_root() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let team_id = "88888888-8888-4888-8888-888888888888";
    let chan_id = "19:chan-sched@thread.tacv2";
    let root_id = "1700000500000";
    c.teams.set_channel_thread(
        team_id,
        chan_id,
        root_id,
        json!({
            "id": root_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:01:00Z",
            "channelIdentity": { "teamId": team_id, "channelId": chan_id },
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> schedule thread check</p>" },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        }),
        vec![],
    );
    let before = c.runtime.threads();
    let chan_ask = channel_activity(
        root_id,
        ChannelThread {
            team_aad_id: team_id,
            channel_id: chan_id,
            root_id,
        },
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> schedule thread check",
        true,
    );
    assert_eq!(c.deliver_activity(&chan_ask, Some(&jwt))?, 200);
    let chan_session = c.wait_for_session(&before)?;
    wait_for_binding(&c.env, &chan_session);
    let chan_native = c.runtime.native_id(&chan_session);
    c.reply_via_cli(&chan_session, "Thread scheduled.")?;
    c.runtime.records(
        &chan_session,
        "Scheduled thread update.",
        &scheduled_author("teams-thread-1"),
    );

    c.teams.delete_channel_thread(team_id, chan_id, root_id);
    let posts_before = c.teams.posts().len();
    run_in_session(
        &c.env,
        &chan_native,
        &["company", "reply", "--text", "Deleted thread update."],
    )
    .failure();
    assert_eq!(
        c.teams.posts().len(),
        posts_before,
        "deleted Teams thread root must refuse with zero posts and never post to top of channel"
    );
    Ok(())
}

/// Teams outage notice mentions the verified waiting member once in the exact
/// channel thread (`msteams.entities` keyed by Entra object ID) and never
/// duplicates or fabricates a mention for another member.
#[test]
fn teams_outage_notice_mentions_waiting_member_once_without_fabricating() -> anyhow::Result<()> {
    let mut c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let team_id = "88888888-8888-4888-8888-888888888888";
    let chan_id = "19:chan-outage@thread.tacv2";
    let root_id = "1700000900000";
    let followup_id = "1700000905000";
    c.teams.set_channel_thread(
        team_id,
        chan_id,
        root_id,
        json!({
            "id": root_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:01:00Z",
            "channelIdentity": { "teamId": team_id, "channelId": chan_id },
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> initial check</p>" },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        }),
        vec![json!({
            "id": followup_id,
            "replyToId": root_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:05:00Z",
            "channelIdentity": { "teamId": team_id, "channelId": chan_id },
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> outage check</p>" },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        })],
    );

    let before = c.runtime.threads();
    let initial = channel_activity(
        root_id,
        ChannelThread {
            team_aad_id: team_id,
            channel_id: chan_id,
            root_id,
        },
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> initial check",
        true,
    );
    assert_eq!(c.deliver_activity(&initial, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    c.reply_via_cli(&session, "Initial answer.")?;
    let posts_after_initial = c.wait_for_posts(1)?.len();

    c.runtime.flag("send-failure", true);
    let followup = channel_activity(
        followup_id,
        ChannelThread {
            team_aad_id: team_id,
            channel_id: chan_id,
            root_id,
        },
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> outage check",
        true,
    );
    assert_eq!(c.deliver_activity(&followup, Some(&jwt))?, 200);

    wait_condition(
        "runner records outage failure before advancing clock",
        Duration::from_secs(20),
        || {
            let out = c
                .env
                .instrukt(c.env.home())
                .args(["events", "status", "--json"])
                .output()
                .ok();
            out.and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
                .and_then(|v| v["conversations"]["conversations"].as_array().cloned())
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row["conversation"]
                            .as_str()
                            .is_some_and(|conv| conv.contains(chan_id))
                            && row["failures"].as_array().is_some_and(|f| !f.is_empty())
                    })
                })
        },
    )?;
    c.clock.advance_seconds(90);

    let expected_conv = format!("{chan_id};messageid={root_id}");
    wait_condition(
        "Teams outage notice posted with waiting member mention",
        Duration::from_secs(30),
        || c.teams.posts().len() > posts_after_initial,
    )?;

    let posts = c.teams.posts();
    assert_eq!(
        posts.len(),
        posts_after_initial + 1,
        "expected exactly one outage notice: {posts:#?}"
    );
    let notice = &posts[posts_after_initial];
    assert_eq!(notice.conversation_id, expected_conv);
    assert_eq!(
        notice.card_body_text.as_deref(),
        Some(format!("<at>Ada Example</at> {NOTICE}").as_str())
    );
    assert_eq!(
        notice.card_mentions,
        Some(json!([{
            "type": "mention",
            "text": "<at>Ada Example</at>",
            "mentioned": {
                "id": USER_ADA_ID,
                "name": "Ada Example",
            }
        }]))
    );

    let inputs_before = c.runtime.message_count(&session);
    c.clock.advance_seconds(150);
    c.runtime.flag("send-failure", false);
    wait("saved follow-up delivered after recovery", || {
        c.runtime.message_count(&session) == inputs_before + 1
    });
    c.reply_via_cli(&session, "Recovered answer.")?;
    let all_posts = c.wait_for_posts(posts_after_initial + 2)?;
    let notice_count = all_posts
        .iter()
        .filter(|p| {
            p.card_body_text
                .as_deref()
                .is_some_and(|t| t.contains(NOTICE))
        })
        .count();
    assert_eq!(notice_count, 1, "outage notice must fire exactly once");
    let run_log = std::fs::read_to_string(c.env.log_dir().join("run.log"))?;
    assert!(
        omitted_mention_records(&run_log).is_empty(),
        "outage notice that kept its mention must not emit notice_mention_omitted"
    );
    Ok(())
}

fn omitted_mention_records(run_log: &str) -> Vec<BTreeMap<String, String>> {
    run_log
        .lines()
        .map(common::parse_logfmt_fields)
        .filter(|fields| fields.get("event").map(String::as_str) == Some("notice_mention_omitted"))
        .collect()
}

/// Set up an answered Teams channel thread and deliver an unnamed follow-up
/// message while the runtime refuses sends, stopping just before the outage
/// notice window fires so the caller can inject a directory degradation.
fn prepare_teams_unnamed_outage_followup(
    chan_id: &str,
    root_id: &str,
    followup_id: &str,
    secret_body_marker: &str,
) -> anyhow::Result<(TeamsCompany, String, usize)> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let team_id = "88888888-8888-4888-8888-888888888888";
    c.teams.set_channel_thread(
        team_id,
        chan_id,
        root_id,
        json!({
            "id": root_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:01:00Z",
            "channelIdentity": { "teamId": team_id, "channelId": chan_id },
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> initial check</p>" },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        }),
        vec![json!({
            "id": followup_id,
            "replyToId": root_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:05:00Z",
            "channelIdentity": { "teamId": team_id, "channelId": chan_id },
            "from": { "user": { "id": USER_ADA_ID, "displayName": "" } },
            "body": { "contentType": "html", "content": format!("<p><at id=\"0\">office</at> {secret_body_marker}</p>") },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        })],
    );

    let before = c.runtime.threads();
    let initial = channel_activity(
        root_id,
        ChannelThread {
            team_aad_id: team_id,
            channel_id: chan_id,
            root_id,
        },
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> initial check",
        true,
    );
    assert_eq!(c.deliver_activity(&initial, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    c.reply_via_cli(&session, "Initial answer.")?;
    let posts_after_initial = c.wait_for_posts(1)?.len();

    c.runtime.flag("send-failure", true);
    let followup = channel_activity(
        followup_id,
        ChannelThread {
            team_aad_id: team_id,
            channel_id: chan_id,
            root_id,
        },
        USER_ADA_ID,
        "",
        &format!("<at>office</at> {secret_body_marker}"),
        true,
    );
    assert_eq!(c.deliver_activity(&followup, Some(&jwt))?, 200);

    wait_condition(
        "runner records outage failure before advancing clock",
        Duration::from_secs(20),
        || {
            let out = c
                .env
                .instrukt(c.env.home())
                .args(["events", "status", "--json"])
                .output()
                .ok();
            out.and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
                .and_then(|v| v["conversations"]["conversations"].as_array().cloned())
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row["conversation"]
                            .as_str()
                            .is_some_and(|conv| conv.contains(chan_id))
                            && row["failures"].as_array().is_some_and(|f| !f.is_empty())
                    })
                })
        },
    )?;

    Ok((
        c,
        format!("{chan_id};messageid={root_id}"),
        posts_after_initial,
    ))
}

/// When the waiting member's display name is absent from the activity and the
/// Entra directory lookup fails, the outage notice still posts without a
/// mention and emits one sanitized `notice_mention_omitted` log record with
/// `cause=lookup_failed`.
#[test]
fn teams_outage_notice_logs_omitted_mention_on_directory_lookup_failure() -> anyhow::Result<()> {
    let chan_id = "19:chan-outage-lookup@thread.tacv2";
    let root_id = "1700000910000";
    let followup_id = "1700000915000";
    let secret_body = "PRIVATE-LOOKUP-FAILURE-BODY";
    let (mut c, expected_conv, posts_after_initial) =
        prepare_teams_unnamed_outage_followup(chan_id, root_id, followup_id, secret_body)?;

    c.teams.set_graph_unavailable(true);
    c.clock.advance_seconds(90);

    wait_condition(
        "Teams outage notice posted without mention on Graph failure",
        Duration::from_secs(30),
        || c.teams.posts().len() > posts_after_initial,
    )?;

    let posts = c.teams.posts();
    let notice = &posts[posts_after_initial];
    assert_eq!(notice.conversation_id, expected_conv);
    assert_eq!(notice.card_body_text.as_deref(), Some(NOTICE));
    assert!(notice.card_mentions.is_none());

    wait_condition(
        "run.log records notice_mention_omitted",
        Duration::from_secs(10),
        || {
            std::fs::read_to_string(c.env.log_dir().join("run.log"))
                .map(|log| !omitted_mention_records(&log).is_empty())
                .unwrap_or(false)
        },
    )?;

    let run_log = std::fs::read_to_string(c.env.log_dir().join("run.log"))?;
    let records = omitted_mention_records(&run_log);
    assert_eq!(
        records.len(),
        1,
        "expected one omitted-mention record: {records:#?}"
    );
    let record = &records[0];
    assert_eq!(record.get("company").map(String::as_str), Some(COMPANY));
    assert_eq!(record.get("connector").map(String::as_str), Some("teams"));
    assert_eq!(
        record.get("conversation").map(String::as_str),
        Some(expected_conv.as_str())
    );
    assert_eq!(record.get("msg").map(String::as_str), Some(followup_id));
    assert_eq!(
        record.get("item").map(String::as_str),
        Some("waiting_member_mention")
    );
    assert_eq!(
        record.get("cause").map(String::as_str),
        Some("lookup_failed")
    );
    let error_field = record
        .get("error")
        .ok_or_else(|| anyhow!("expected classified error field on lookup_failed record"))?;
    assert!(!error_field.contains("http://"));
    assert!(!error_field.contains("https://"));
    assert!(!error_field.contains("graph.microsoft.com"));
    assert!(!error_field.contains("/v1.0/"));
    assert!(!error_field.contains(USER_ADA_ID));
    for line in run_log
        .lines()
        .filter(|l| l.contains("notice_mention_omitted"))
    {
        assert!(!line.contains("http://"), "unexpected URL in log: {line}");
        assert!(!line.contains("https://"), "unexpected URL in log: {line}");
        assert!(
            !line.contains(USER_ADA_ID),
            "unexpected member id in log: {line}"
        );
    }
    assert!(!run_log.contains(secret_body));
    assert!(!run_log.contains("synthetic-graph-access-token"));
    Ok(())
}

/// When the waiting member's display name is absent from the activity and the
/// directory reports they are no longer a full tenant member (e.g. Guest), the
/// outage notice still posts without a mention and emits one sanitized
/// `notice_mention_omitted` log record with `cause=not_full_member`.
#[test]
fn teams_outage_notice_logs_omitted_mention_for_non_full_member() -> anyhow::Result<()> {
    let chan_id = "19:chan-outage-guest@thread.tacv2";
    let root_id = "1700000920000";
    let followup_id = "1700000925000";
    let secret_body = "PRIVATE-GUEST-MEMBER-BODY";
    let (mut c, expected_conv, posts_after_initial) =
        prepare_teams_unnamed_outage_followup(chan_id, root_id, followup_id, secret_body)?;

    c.teams.set_user_guest(USER_ADA_ID, true);
    c.clock.advance_seconds(90);

    wait_condition(
        "Teams outage notice posted without mention for guest member",
        Duration::from_secs(30),
        || c.teams.posts().len() > posts_after_initial,
    )?;

    let posts = c.teams.posts();
    let notice = &posts[posts_after_initial];
    assert_eq!(notice.conversation_id, expected_conv);
    assert_eq!(notice.card_body_text.as_deref(), Some(NOTICE));
    assert!(notice.card_mentions.is_none());

    wait_condition(
        "run.log records notice_mention_omitted",
        Duration::from_secs(10),
        || {
            std::fs::read_to_string(c.env.log_dir().join("run.log"))
                .map(|log| !omitted_mention_records(&log).is_empty())
                .unwrap_or(false)
        },
    )?;

    let run_log = std::fs::read_to_string(c.env.log_dir().join("run.log"))?;
    let records = omitted_mention_records(&run_log);
    assert_eq!(
        records.len(),
        1,
        "expected one omitted-mention record: {records:#?}"
    );
    let record = &records[0];
    assert_eq!(record.get("company").map(String::as_str), Some(COMPANY));
    assert_eq!(record.get("connector").map(String::as_str), Some("teams"));
    assert_eq!(
        record.get("conversation").map(String::as_str),
        Some(expected_conv.as_str())
    );
    assert_eq!(record.get("msg").map(String::as_str), Some(followup_id));
    assert_eq!(
        record.get("item").map(String::as_str),
        Some("waiting_member_mention")
    );
    assert_eq!(
        record.get("cause").map(String::as_str),
        Some("not_full_member")
    );
    assert!(!run_log.contains(secret_body));
    assert!(!run_log.contains("synthetic-graph-access-token"));
    Ok(())
}

/// Teams shared-space `--reply-to-me` refuses without posting when the space's
/// RSC message-read consent (`ChannelMessage.Read.Group` / `ChatMessage.Read.Chat`)
/// is missing, while ordinary outreach without `--reply-to-me` still works.
#[test]
fn teams_shared_space_reply_to_me_requires_readable_history() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let ada_chat = "a:1personal-ada-shared-q";
    let group_id = "19:group-qa@thread.v2";
    let team_id = "88888888-8888-4888-8888-888888888888";
    let chan_id = "19:chan-qa@thread.tacv2";
    c.teams.install_for(USER_ADA_ID, ada_chat);
    c.teams
        .set_chat_members(group_id, vec![USER_ADA_ID, USER_BOB_ID]);
    c.teams.add_channel(TeamChannel {
        team_id,
        team_name: "Ops",
        channel_id: chan_id,
        name: "General",
    });

    let before = c.runtime.threads();
    let ask = personal_activity(
        "parity-pm-ask-1",
        ada_chat,
        USER_ADA_ID,
        "Ada Example",
        "Ask the group and channel.",
    );
    assert_eq!(c.deliver_activity(&ask, Some(&jwt))?, 200);
    let asking = c.wait_for_session(&before)?;

    let grp_init_id = "parity-grp-init-1";
    c.teams.set_chat_messages(
        group_id,
        vec![json!({
            "id": grp_init_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:10:00Z",
            "from": { "user": { "id": USER_BOB_ID, "displayName": "Bob Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> hi group</p>" },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        })],
    );
    let before = c.runtime.threads();
    let grp_init = group_chat_activity(
        grp_init_id,
        group_id,
        USER_BOB_ID,
        "Bob Example",
        "<at>office</at> hi group",
        true,
    );
    assert_eq!(c.deliver_activity(&grp_init, Some(&jwt))?, 200);
    let _grp_session = c.wait_for_session(&before)?;

    c.teams
        .set_channel_history_forbidden(team_id, chan_id, true);
    c.teams.set_chat_history_forbidden(group_id, true);

    let chan_err = match c.company(
        Some(&asking),
        &[
            "message",
            "--to",
            "#Ops/General",
            "--text",
            "Who owns release?",
            "--reply-to-me",
        ],
    )? {
        Ok(out) => return Err(anyhow!("expected channel refusal, got: {out}")),
        Err(err) => err,
    };
    assert!(
        chan_err.contains("ChannelMessage.Read.Group"),
        "expected ChannelMessage.Read.Group refusal, got: {chan_err}"
    );
    let grp_err = match c.company(
        Some(&asking),
        &[
            "message",
            "--to",
            group_id,
            "--text",
            "Who owns triage?",
            "--reply-to-me",
        ],
    )? {
        Ok(out) => return Err(anyhow!("expected group refusal, got: {out}")),
        Err(err) => err,
    };
    assert!(
        grp_err.contains("ChatMessage.Read.Chat"),
        "expected ChatMessage.Read.Chat refusal, got: {grp_err}"
    );
    assert!(
        c.teams.posts().is_empty(),
        "withheld history consent must refuse before any Bot Connector post"
    );

    c.company(
        Some(&asking),
        &[
            "message",
            "--to",
            "#Ops/General",
            "--text",
            "Release is green.",
        ],
    )?
    .map_err(anyhow::Error::msg)?;
    c.company(
        Some(&asking),
        &["message", "--to", group_id, "--text", "Triage is green."],
    )?
    .map_err(anyhow::Error::msg)?;
    assert_eq!(c.teams.posts().len(), 2);

    c.teams
        .set_channel_history_forbidden(team_id, chan_id, false);
    c.teams.set_chat_history_forbidden(group_id, false);
    c.company(
        Some(&asking),
        &[
            "message",
            "--to",
            "#Ops/General",
            "--text",
            "Who owns release?",
            "--reply-to-me",
        ],
    )?
    .map_err(anyhow::Error::msg)?;
    c.company(
        Some(&asking),
        &[
            "message",
            "--to",
            group_id,
            "--text",
            "Who owns triage?",
            "--reply-to-me",
        ],
    )?
    .map_err(anyhow::Error::msg)?;
    assert_eq!(c.teams.posts().len(), 4);
    Ok(())
}

/// Teams `--reply-to-me` targeting an existing channel thread refuses without
/// posting and names `ChannelMessage.Read.Group` when channel message-read
/// consent is withheld, then posts once consent is restored.
#[test]
fn teams_thread_reply_to_me_names_missing_channel_read_consent() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let ada_chat = "a:1personal-ada-thread-consent";
    let team_id = "88888888-8888-4888-8888-888888888888";
    let chan_id = "19:chan-thread-consent@thread.tacv2";
    let root_id = "1700000950000";
    let thread_conv = format!("{chan_id};messageid={root_id}");

    c.teams.install_for(USER_ADA_ID, ada_chat);
    c.teams.add_channel(TeamChannel {
        team_id,
        team_name: "Ops",
        channel_id: chan_id,
        name: "General",
    });
    c.teams.set_channel_thread(
        team_id,
        chan_id,
        root_id,
        json!({
            "id": root_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:15:00Z",
            "channelIdentity": { "teamId": team_id, "channelId": chan_id },
            "from": { "user": { "id": USER_BOB_ID, "displayName": "Bob Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> thread start</p>" },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        }),
        vec![],
    );

    let before = c.runtime.threads();
    let ask = personal_activity(
        "parity-pm-thread-consent-1",
        ada_chat,
        USER_ADA_ID,
        "Ada Example",
        "Ask in the thread.",
    );
    assert_eq!(c.deliver_activity(&ask, Some(&jwt))?, 200);
    let asking = c.wait_for_session(&before)?;

    let before = c.runtime.threads();
    let thread_init = channel_activity(
        root_id,
        ChannelThread {
            team_aad_id: team_id,
            channel_id: chan_id,
            root_id,
        },
        USER_BOB_ID,
        "Bob Example",
        "<at>office</at> thread start",
        true,
    );
    assert_eq!(c.deliver_activity(&thread_init, Some(&jwt))?, 200);
    let _thread_session = c.wait_for_session(&before)?;

    c.teams
        .set_channel_history_forbidden(team_id, chan_id, true);
    let thread_err = match c.company(
        Some(&asking),
        &[
            "message",
            "--to",
            &thread_conv,
            "--text",
            "Who owns the thread item?",
            "--reply-to-me",
        ],
    )? {
        Ok(out) => return Err(anyhow!("expected thread consent refusal, got: {out}")),
        Err(err) => err,
    };
    assert!(
        thread_err.contains("ChannelMessage.Read.Group"),
        "expected ChannelMessage.Read.Group refusal for thread, got: {thread_err}"
    );
    assert!(
        c.teams.posts().is_empty(),
        "withheld channel read consent on thread must post nothing"
    );

    c.teams
        .set_channel_history_forbidden(team_id, chan_id, false);
    c.company(
        Some(&asking),
        &[
            "message",
            "--to",
            &thread_conv,
            "--text",
            "Who owns the thread item?",
            "--reply-to-me",
        ],
    )?
    .map_err(anyhow::Error::msg)?;
    assert_eq!(c.teams.posts().len(), 1);
    assert_eq!(c.teams.posts()[0].conversation_id, thread_conv);
    Ok(())
}

#[test]
fn teams_status_emits_typing_without_posting_chat_messages() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let personal_conv = "a:1personal-ada-status";
    let before = c.runtime.threads();
    let ask = personal_activity(
        "parity-pm-status-1",
        personal_conv,
        USER_ADA_ID,
        "Ada Example",
        "Check status behavior",
    );
    assert_eq!(c.deliver_activity(&ask, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    wait_for_binding(&c.env, &session);
    let native = c.runtime.native_id(&session);

    let typing_before = c.teams.typing_events().len();
    run_in_session(
        &c.env,
        &native,
        &["company", "status", "--text", "Checking ledger"],
    )
    .success();
    wait_condition(
        "Teams status update emits a Bot Connector typing activity",
        Duration::from_secs(10),
        || c.teams.typing_events().len() > typing_before,
    )?;
    assert!(
        c.teams.posts().is_empty(),
        "Teams status must never post a chat message"
    );
    Ok(())
}

#[test]
fn teams_thread_link_enforces_admin_standing_and_personal_delivery_order() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let team_id = "88888888-8888-4888-8888-888888888888";
    let chan_id = "19:chan-link@thread.tacv2";
    let root_id = "1700000700000";
    let bob_reply_id = "1700000705000";
    let ada_reply_id = "1700000710000";
    let msg = |id: &str, root: Option<&str>, uid: &str, name: &str, text: &str| {
        json!({
            "id": id,
            "replyToId": root,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:01:00Z",
            "channelIdentity": { "teamId": team_id, "channelId": chan_id },
            "from": { "user": { "id": uid, "displayName": name } },
            "body": { "contentType": "html", "content": format!("<p><at id=\"0\">office</at> {text}</p>") },
            "mentions": [{ "id": 0, "mentionText": "office", "mentioned": { "application": { "id": APP_ID, "displayName": "office" } } }],
            "attachments": [],
        })
    };
    c.teams.set_channel_thread(
        team_id,
        chan_id,
        root_id,
        msg(root_id, None, USER_BOB_ID, "Bob Example", "Need help"),
        vec![
            msg(
                bob_reply_id,
                Some(root_id),
                USER_BOB_ID,
                "Bob Example",
                "Can I get the thread link?",
            ),
            msg(
                ada_reply_id,
                Some(root_id),
                USER_ADA_ID,
                "Ada Example",
                "Send me the thread link",
            ),
        ],
    );

    let before = c.runtime.threads();
    let bob_ask = channel_activity(
        bob_reply_id,
        ChannelThread {
            team_aad_id: team_id,
            channel_id: chan_id,
            root_id,
        },
        USER_BOB_ID,
        "Bob Example",
        "<at>office</at> Can I get the thread link?",
        true,
    );
    assert_eq!(c.deliver_activity(&bob_ask, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    wait_for_binding(&c.env, &session);
    let native = c.runtime.native_id(&session);

    // Non-admin Bob is refused with zero posts.
    run_in_session(
        &c.env,
        &native,
        &[
            "company",
            "reply",
            "--thread-link",
            "--text",
            "No link for Bob",
        ],
    )
    .failure();
    assert!(c.teams.posts().is_empty());
    c.reply_via_cli(&session, "Only an admin can get the thread link.")?;

    // Admin Ada without personal app installed refuses without posting shared reply.
    let inputs_before = c.runtime.message_count(&session);
    let ada_ask = channel_activity(
        ada_reply_id,
        ChannelThread {
            team_aad_id: team_id,
            channel_id: chan_id,
            root_id,
        },
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> Send me the thread link",
        true,
    );
    assert_eq!(c.deliver_activity(&ada_ask, Some(&jwt))?, 200);
    wait("Ada's turn delivered", || {
        c.runtime.message_count(&session) == inputs_before + 1
    });

    let posts_before = c.teams.posts().len();
    run_in_session(
        &c.env,
        &native,
        &[
            "company",
            "reply",
            "--thread-link",
            "--text",
            "Check your DM.",
        ],
    )
    .failure();
    assert_eq!(c.teams.posts().len(), posts_before);

    // Once Ada's personal app is installed, private link DM lands first, then shared reply.
    let ada_chat = "a:1personal-ada-link";
    c.teams.install_for(USER_ADA_ID, ada_chat);
    run_in_session(
        &c.env,
        &native,
        &[
            "company",
            "reply",
            "--thread-link",
            "--text",
            "Check your DM.",
        ],
    )
    .success();
    let posts = c.teams.posts();
    assert_eq!(posts.len(), posts_before + 2);
    let link = format!("https://example.test/threads/{native}");
    assert_eq!(posts[posts_before].conversation_id, ada_chat);
    assert!(
        posts[posts_before]
            .text
            .as_deref()
            .is_some_and(|t| t.contains(&link)),
        "private personal DM must arrive first carrying the thread link: {posts:#?}"
    );
    assert_eq!(
        posts[posts_before + 1].conversation_id,
        format!("{chan_id};messageid={root_id}")
    );
    assert_eq!(
        posts[posts_before + 1].card_body_text.as_deref(),
        Some("Check your DM.")
    );
    Ok(())
}

#[test]
fn teams_mcp_sign_in_delivers_private_dm_and_refuses_uninstalled_app() -> anyhow::Result<()> {
    let oauth = FakeOAuthMcp::start(OAuthMcpOptions {
        name: "archive".to_owned(),
        registration_supported: true,
        pkce_s256_supported: true,
        iss_parameter_supported: true,
        openid_provider: true,
        signed_return_supported: true,
        id_token_algs: None,
        ema_jwt_bearer_supported: false,
        expected_client: None,
    });
    let c = TeamsCompany::start(false)?;
    patch_company(
        &c.env,
        COMPANY,
        &format!(
            "mcp:\n  archive:\n    url: '{}'\n    description: Company archive\n    speaker_login: sign-in\n",
            oauth.mcp_url
        ),
    );
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let ada_chat = "a:1personal-ada-signin";
    c.teams.install_for(USER_ADA_ID, ada_chat);
    let before = c.runtime.threads();
    let ask = personal_activity(
        "parity-pm-signin-1",
        ada_chat,
        USER_ADA_ID,
        "Ada Example",
        "Send Bob a sign-in link.",
    );
    assert_eq!(c.deliver_activity(&ask, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    wait_for_binding(&c.env, &session);
    let native = c.runtime.native_id(&session);

    let posts_before = c.teams.posts().len();
    run_in_session(
        &c.env,
        &native,
        &["mcp", "sign-in", "archive", "--to", "bob@example.com"],
    )
    .failure();
    assert_eq!(c.teams.posts().len(), posts_before);

    let bob_chat = "a:1personal-bob-signin";
    c.teams.install_for(USER_BOB_ID, bob_chat);
    run_in_session(
        &c.env,
        &native,
        &["mcp", "sign-in", "archive", "--to", "bob@example.com"],
    )
    .success();
    let posts = c.teams.posts();
    assert_eq!(posts.len(), posts_before + 1);
    let sign_in_post = posts
        .last()
        .ok_or_else(|| anyhow!("missing sign-in post"))?;
    assert_eq!(sign_in_post.conversation_id, bob_chat);
    assert!(
        sign_in_post
            .text
            .as_deref()
            .is_some_and(|t| t.contains(&oauth.base_url)),
        "sign-in DM must contain the OAuth sign-in link"
    );
    Ok(())
}

#[test]
fn teams_customer_channel_refuses_locally_with_zero_microsoft_calls() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let wire_before = c.teams.total_wire_requests();
    for args in [
        vec!["customer-channel", "show", "--customer", "erp:cust-1"],
        vec![
            "customer-channel",
            "ensure",
            "--customer",
            "erp:cust-1",
            "--name",
            "cust-acme",
        ],
    ] {
        let err = match c.company(None, &args)? {
            Ok(out) => return Err(anyhow!("expected customer-channel refusal, got: {out}")),
            Err(err) => err,
        };
        assert!(
            err.contains("cannot provide customer channels"),
            "unexpected customer-channel refusal on Teams: {err}"
        );
    }
    assert_eq!(
        c.teams.total_wire_requests(),
        wire_before,
        "unsupported customer-channel on Teams must make zero Microsoft wire requests"
    );
    Ok(())
}
