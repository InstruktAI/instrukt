//! Shared behavioral parity acceptance suite across both internal company
//! messaging connectors (`slack` and `teams`) through the real compiled
//! `instrukt` binary, isolated homes, ephemeral NATS, and controlled loopback
//! provider fixtures (`FakeSlack`, `FakeTeams`, `FakeT3`, `FakeMcp`,
//! `FakeOAuthMcp`).
//!
//! Exercises equivalent user outcomes, unattended scheduled delivery and
//! credential separation, revoked-access refusal, restart/registration
//! continuity, Teams outage waiting-member mentions, Teams shared-space
//! `--reply-to-me` history readability, Teams CLI parity surfaces (`status`,
//! `--thread-link`, `mcp sign-in --to`, `customer-channel` refusal), and
//! native Slack scheduling lifecycle (timezone offset, inspect, cancel +
//! replace, cancel before fire).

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

const STEVEN_ERP: &str = "steven-erp-login";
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

/// Slack parity & scheduled delivery acceptance:
/// - Interactive DM turn uses member credentials; unattended runtime scheduled
///   wakeup uses company credentials (`--operator` and `--thread-link` refused)
///   and posts only to the bound destination across recurrence and restart.
/// - Revoked DM membership (guest or deactivated) and archived/unjoined
///   channels fail closed on unattended `company reply` with zero posts.
/// - Native Slack scheduling supports explicit timezone offsets, inspection,
///   cancel + replace, and cancellation before delivery.
#[test]
fn unattended_scheduled_delivery_and_revoked_access_on_slack() -> anyhow::Result<()> {
    let erp = FakeMcp::start("erp", &[(STEVEN_ERP, "steven"), (ACME_ERP, "acme")]);
    let hosting = FakeMcp::start("hosting", &[(OPERATOR_HOSTING, "operator")]);
    let mut c = Company::on(
        common::TestEnv::new(),
        ", history: false",
        &format!(
            "mcp: {{hosting: {{url: '{}', description: Host ops, login: '${{OPERATOR_HOSTING}}'}}}}\n",
            hosting.url
        ),
        "",
    );
    set_secret(&c.env, None, "OPERATOR_HOSTING", OPERATOR_HOSTING);
    set_secret(&c.env, Some(COMPANY), "STEVEN_ERP", STEVEN_ERP);
    set_secret(&c.env, Some(COMPANY), "ACME_ERP", ACME_ERP);
    patch_company(
        &c.env,
        COMPANY,
        &format!(
            "members:\n  steven: {{name: Steven Example, email: steven@example.com, credentials: {{erpnext: '${{STEVEN_ERP}}'}}}}\nmcp:\n  erpnext: {{url: '{}', description: Company ERP, credential: erpnext, login: '${{ACME_ERP}}'}}\n",
            erp.url
        ),
    );
    c.slack.set_admin("USTEVEN", true);
    c.slack.set_dm_channel("USTEVEN", "D_STEVEN");
    c.slack.add_channel("C_OPS", "ops", false, false, true);
    c.run();

    // 1. Interactive DM turn: uses Steven's own MCP credential and settles.
    c.slack.direct("D_STEVEN", "USTEVEN", "Remind me later.");
    let dm_session = c.session();
    wait_for_binding(&c.env, &dm_session);
    let dm_native = c.runtime.native_id(&dm_session);

    let erp_before = erp.received().len();
    run_in_session(
        &c.env,
        &dm_native,
        &["mcp", "call", "erpnext", "whoami", "--json", "{}"],
    )
    .success();
    assert_eq!(
        erp.received()[erp_before].authorization.as_deref(),
        Some(STEVEN_ERP)
    );
    c.reply(&dm_session, None, "I will remind you.");
    c.runtime.set_status(&dm_session, "idle");

    // 2. Unattended runtime scheduled wakeup in the same bound DM session:
    //    uses company credential, refuses --operator and --thread-link, and
    //    posts only to D_STEVEN across recurrence and runner restart.
    c.runtime.records(
        &dm_session,
        "Scheduled reminder for steven@example.com: send daily check-in.",
        &scheduled_author("reminder-dm-1"),
    );
    let erp_before = erp.received().len();
    run_in_session(
        &c.env,
        &dm_native,
        &["mcp", "call", "erpnext", "whoami", "--json", "{}"],
    )
    .success();
    assert_eq!(
        erp.received()[erp_before].authorization.as_deref(),
        Some(ACME_ERP),
        "unattended scheduled wakeup must use company credential, never member personal login"
    );
    run_in_session(&c.env, &dm_native, &["mcp", "--operator", "list"]).failure();
    assert!(hosting.received().is_empty());

    let posts_before = c.slack.posts().len();
    run_in_session(
        &c.env,
        &dm_native,
        &["company", "reply", "--thread-link", "--text", "Link?"],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);

    run_in_session(
        &c.env,
        &dm_native,
        &["company", "reply", "--text", "First scheduled check-in."],
    )
    .success();
    let posts = c.slack.posts();
    assert_eq!(posts.len(), posts_before + 1);
    let last = posts.last().ok_or_else(|| anyhow!("missing Slack post"))?;
    assert_eq!(last.channel, "D_STEVEN");
    assert_eq!(last.markdown.as_deref(), Some("First scheduled check-in."));

    // Recurrence + runner restart preserve destination.
    c.kill_runner();
    c.run();
    c.runtime.set_status(&dm_session, "idle");
    c.runtime.records(
        &dm_session,
        "Scheduled reminder recurrence for steven@example.com.",
        &scheduled_author("reminder-dm-1"),
    );
    let posts_before = c.slack.posts().len();
    run_in_session(
        &c.env,
        &dm_native,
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

    // 3. Revoked DM membership fails closed on unattended `company reply` and `company message`.
    c.slack.change("USTEVEN", |p| p.guest = true);
    let posts_before = c.slack.posts().len();
    run_in_session(
        &c.env,
        &dm_native,
        &["company", "reply", "--text", "Should not reach guest."],
    )
    .failure();
    run_in_session(
        &c.env,
        &dm_native,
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
    assert_eq!(
        c.slack.posts().len(),
        posts_before,
        "demoted guest must receive zero posts"
    );

    c.slack.change("USTEVEN", |p| {
        p.guest = false;
        p.deleted = true;
    });
    run_in_session(
        &c.env,
        &dm_native,
        &[
            "company",
            "reply",
            "--text",
            "Should not reach deactivated member.",
        ],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);
    c.slack.change("USTEVEN", |p| p.deleted = false);

    // 4. Channel archival and bot removal fail closed on unattended `company reply`.
    let before_sessions = c.sessions();
    let root = c
        .slack
        .mention("C_OPS", "USTEVEN", "<@UAGENT> Watch #ops", None);
    let chan_session = c.wait_for_new_session(&before_sessions);
    wait_for_binding(&c.env, &chan_session);
    let chan_native = c.runtime.native_id(&chan_session);
    c.reply(&chan_session, None, "Watching #ops.");
    c.runtime.set_status(&chan_session, "idle");
    c.runtime.records(
        &chan_session,
        "Scheduled #ops update.",
        &scheduled_author("reminder-chan-1"),
    );

    c.slack.change_channel("C_OPS", |ch| ch.is_archived = true);
    let posts_before = c.slack.posts().len();
    run_in_session(
        &c.env,
        &chan_native,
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
        &chan_native,
        &["company", "reply", "--text", "Removed bot post."],
    )
    .failure();
    assert_eq!(c.slack.posts().len(), posts_before);

    c.slack.change_channel("C_OPS", |ch| ch.is_member = true);
    run_in_session(
        &c.env,
        &chan_native,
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

    // 5. Native Slack scheduling: >120d refusal, timezone offset, inspect, change (cancel + replace), cancel.
    run_in_session(
        &c.env,
        &dm_native,
        &[
            "company",
            "message",
            "--to",
            "steven@example.com",
            "--text",
            "Too far ahead",
            "--at",
            "2099-06-15T10:00:00+02:00",
        ],
    )
    .failure();

    let offset = jiff::tz::Offset::constant(2);
    let first_utc = jiff::Timestamp::from_second(jiff::Timestamp::now().as_second() + 48 * 3600)?;
    let second_utc = jiff::Timestamp::from_second(first_utc.as_second() + 5400)?;
    let first_at = offset
        .to_datetime(first_utc)
        .strftime("%Y-%m-%dT%H:%M:%S+02:00")
        .to_string();
    let second_at = offset
        .to_datetime(second_utc)
        .strftime("%Y-%m-%dT%H:%M:%S+02:00")
        .to_string();

    let scheduled_out = common::stdout(
        &run_in_session(
            &c.env,
            &dm_native,
            &[
                "company",
                "message",
                "--to",
                "steven@example.com",
                "--text",
                "Original reminder",
                "--at",
                &first_at,
                "--json",
            ],
        )
        .success(),
    );
    let scheduled: Value = serde_json::from_str(&scheduled_out)?;
    let first_id = scheduled["id"]
        .as_str()
        .ok_or_else(|| anyhow!("missing scheduled id"))?
        .to_owned();
    assert_eq!(scheduled["post_at"], first_utc.to_string());

    let list_out = common::stdout(
        &run_in_session(
            &c.env,
            &dm_native,
            &[
                "company",
                "scheduled",
                "list",
                "--to",
                "steven@example.com",
                "--json",
            ],
        )
        .success(),
    );
    let listed: Vec<Value> = serde_json::from_str(&list_out)?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], first_id);

    // Change via cancel + re-schedule.
    run_in_session(
        &c.env,
        &dm_native,
        &["company", "scheduled", "cancel", "--id", &first_id],
    )
    .success();
    let replacement_out = common::stdout(
        &run_in_session(
            &c.env,
            &dm_native,
            &[
                "company",
                "message",
                "--to",
                "steven@example.com",
                "--text",
                "Updated reminder",
                "--at",
                &second_at,
                "--json",
            ],
        )
        .success(),
    );
    let replacement: Value = serde_json::from_str(&replacement_out)?;
    let second_id = replacement["id"]
        .as_str()
        .ok_or_else(|| anyhow!("missing replacement scheduled id"))?
        .to_owned();
    assert_eq!(replacement["post_at"], second_utc.to_string());

    let list_after_change: Vec<Value> = serde_json::from_str(&common::stdout(
        &run_in_session(
            &c.env,
            &dm_native,
            &[
                "company",
                "scheduled",
                "list",
                "--to",
                "steven@example.com",
                "--json",
            ],
        )
        .success(),
    ))?;
    assert_eq!(list_after_change.len(), 1);
    assert_eq!(list_after_change[0]["id"], second_id);

    // Cancel before delivery leaves empty pending schedule.
    run_in_session(
        &c.env,
        &dm_native,
        &["company", "scheduled", "cancel", "--id", &second_id],
    )
    .success();
    let list_after_cancel: Vec<Value> = serde_json::from_str(&common::stdout(
        &run_in_session(
            &c.env,
            &dm_native,
            &[
                "company",
                "scheduled",
                "list",
                "--to",
                "steven@example.com",
                "--json",
            ],
        )
        .success(),
    ))?;
    assert!(list_after_cancel.is_empty());
    Ok(())
}

/// Teams parity & scheduled delivery acceptance:
/// - Native Teams scheduling is refused locally with zero Microsoft wire calls.
/// - Interactive personal turn uses Ada's personal credential; unattended
///   runtime scheduled wakeup uses company credentials (`--operator` and
///   `--thread-link` refused) and preserves native personal Markdown rendering
///   across restart.
/// - Revoked personal standing (disabled, guest, uninstalled), group-chat
///   removal, deleted channel thread root, and Graph outage fail closed on
///   unattended `company reply` with zero posts and no widening.
#[test]
fn unattended_scheduled_delivery_and_revoked_access_on_teams() -> anyhow::Result<()> {
    let erp = FakeMcp::start("erp", &[(ADA_ERP, "ada"), (ACME_ERP, "acme")]);
    let hosting = FakeMcp::start("hosting", &[(OPERATOR_HOSTING, "operator")]);
    let mut c = TeamsCompany::start(false)?;
    set_secret(&c.env, None, "OPERATOR_HOSTING", OPERATOR_HOSTING);
    set_secret(&c.env, Some(COMPANY), "ADA_ERP", ADA_ERP);
    set_secret(&c.env, Some(COMPANY), "ACME_ERP", ACME_ERP);
    // Add host-level operator MCP server for --operator isolation proof.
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
    let personal_conv = "a:1personal-ada-sched";
    c.teams.install_for(USER_ADA_ID, personal_conv);

    // 1. Interactive personal turn: Ada's personal credential + native Markdown reply.
    let before = c.runtime.threads();
    let ask = personal_activity(
        "parity-pm-sched-1",
        personal_conv,
        USER_ADA_ID,
        "Ada Example",
        "Remind me tomorrow morning.",
    );
    assert_eq!(c.deliver_activity(&ask, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    wait_for_binding(&c.env, &session);
    let native = c.runtime.native_id(&session);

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
    let initial_posts = c.wait_for_posts(1)?;
    assert_eq!(initial_posts[0].conversation_id, personal_conv);
    assert_eq!(
        initial_posts[0].text.as_deref(),
        Some("Scheduled via runtime.")
    );
    assert!(initial_posts[0].card_body_text.is_none());

    // 2. Native Teams scheduling commands fail locally with ZERO Microsoft wire calls.
    let wire_before = c.teams.total_wire_requests();
    for args in [
        vec![
            "message",
            "--to",
            "ada@example.com",
            "--text",
            "Later",
            "--at",
            "2099-01-01T09:00:00Z",
        ],
        vec!["scheduled", "list"],
        vec!["scheduled", "cancel", "--id", "Q123"],
    ] {
        assert!(
            c.company(Some(&session), &args)?.is_err(),
            "Teams must refuse native scheduling command: {args:?}"
        );
    }
    assert_eq!(
        c.teams.total_wire_requests(),
        wire_before,
        "refused Teams native scheduling commands must make zero Microsoft wire requests"
    );

    // 3. Unattended runtime scheduled wakeup in Ada's bound personal session:
    //    uses company credential, refuses --operator and --thread-link, and
    //    posts native personal Markdown back to `personal_conv`.
    c.runtime.records(
        &session,
        "Scheduled reminder for ada@example.com: review weekly numbers.",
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

    // 4. Restart with same registration preserves the exact destination.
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

    // 5. Revoked personal standing & Graph outage fail closed with zero posts.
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
    c.teams.set_graph_unavailable(false);

    // 6. Group chat removal & deleted channel thread root refuse with zero posts (no widening).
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

    // 1. Open and settle the channel thread session normally first.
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

    // 2. Simulate runtime send outage on Ada's follow-up in the same thread.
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

    // Wait until the runner has hit the failed send and recorded a failure for
    // this conversation, then advance the operator clock past one minute.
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

    // Advancing the clock further does not duplicate the notice; recovering
    // delivers the saved question and answers cleanly.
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

    // Establish an asking session + a held group-chat reference.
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

    // Withhold RSC history reads on both channel and group chat.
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

    // Ordinary outreach without `--reply-to-me` still works in both spaces.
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

    // Restoring RSC history consent allows `--reply-to-me` in both spaces.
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

/// Teams CLI parity surfaces at the real connector boundary:
/// - `company status` emits best-effort typing indicator only; `--clear` is a no-op.
/// - `company reply --thread-link` enforces admin standing + personal destination
///   (refuses non-admin or uninstalled app without posting shared reply; delivers
///   private DM link first before shared reply when eligible).
/// - `mcp sign-in --to <email>` delivers a private sign-in DM on Teams and refuses
///   when the app is not installed for the target member.
/// - `company customer-channel` refuses locally on Teams with zero Microsoft calls.
#[test]
fn teams_cli_parity_surfaces_status_thread_link_sign_in_and_customer_channel() -> anyhow::Result<()>
{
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
    let team_id = "88888888-8888-4888-8888-888888888888";
    let chan_id = "19:chan-parity@thread.tacv2";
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
        msg(root_id, None, USER_BOB_ID, "Bob Example", "Need status"),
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

    // 1. Bob (non-admin) starts the thread: `company status` sends typing only,
    //    `--clear` is a no-op, and `--thread-link` is refused with zero posts.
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

    let typing_before = c.teams.typing_events().len();
    run_in_session(
        &c.env,
        &native,
        &["company", "status", "--text", "Checking permissions"],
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
    assert_eq!(c.teams.posts().len(), 1);

    // 2. Ada (admin) asks in the same thread:
    //    - Without personal app installed, `--thread-link` fails and posts NO shared reply.
    //    - With personal app installed, private link DM lands first, then shared reply.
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
    assert_eq!(
        c.teams.posts().len(),
        posts_before,
        "missing personal app must refuse --thread-link without posting shared reply"
    );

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

    // 3. `instrukt mcp sign-in archive --to bob@example.com`:
    //    refused when app is not installed for Bob; succeeds to Bob's personal chat when installed.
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

    // 4. `instrukt company customer-channel` refuses locally on Teams with ZERO Microsoft calls.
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
        let err = match c.company(Some(&session), &args)? {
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
