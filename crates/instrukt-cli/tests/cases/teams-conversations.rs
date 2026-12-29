//! End-to-end Microsoft Teams conversation journeys (`UC-TM1..UC-TM7`),
//! runtime-input snapshots, receiver refusal boundaries, and Microsoft call
//! cost verification through the real `instrukt` binary (`webhooks serve`,
//! `run`, `company reply`, and `status`) against the loopback `FakeTeams`
//! Microsoft boundary.

use std::collections::BTreeMap;
use std::time::Duration;

use instrukt_company::conversations::EDIT_AFTER_ACCEPTANCE;
use serde_json::json;

use crate::fixtures::teams::{
    APP_ID, BOT_ID, ChannelThread, DRIVE_ADA_ID, HostedFile, SHAREPOINT_ORIGIN, TENANT_ID,
    TeamChannel, TeamsCompany, USER_ADA_ID, USER_BOB_ID, channel_activity, edited,
    group_chat_activity, next_activity_id, personal_activity, wait_condition,
};

fn parse_logfmt_fields(line: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    let mut rest = line.trim();
    while !rest.is_empty() {
        rest = rest.trim_start();
        let Some((key, after_eq)) = rest.split_once('=') else {
            break;
        };
        let key_token = key.rsplit_once(char::is_whitespace).map_or(key, |(_, k)| k);
        if let Some(quoted) = after_eq.strip_prefix('"') {
            let mut value = String::new();
            let mut chars = quoted.chars();
            let mut consumed = 0usize;
            while let Some(ch) = chars.next() {
                consumed += ch.len_utf8();
                if ch == '\\'
                    && let Some(escaped) = chars.next()
                {
                    consumed += escaped.len_utf8();
                    value.push(escaped);
                    continue;
                }
                if ch == '"' {
                    break;
                }
                value.push(ch);
            }
            fields.insert(key_token.to_owned(), value);
            rest = &quoted[consumed..];
        } else {
            let end = after_eq.find(char::is_whitespace).unwrap_or(after_eq.len());
            fields.insert(key_token.to_owned(), after_eq[..end].to_owned());
            rest = &after_eq[end..];
        }
    }
    fields
}

// spec: project/instrukt/spec/feature/company/teams-conversations UC-TM1
#[test]
fn personal_question_gets_only_a_private_reply() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let conv_id = "a:1personal-ada-uc-tm1";
    let activity = personal_activity(
        &next_activity_id("pm"),
        conv_id,
        USER_ADA_ID,
        "Ada Example",
        "Can you summarize today's release notes?",
    );

    let before = c.runtime.threads();
    let status = c.deliver_activity(&activity, Some(&jwt))?;
    assert_eq!(status, 200);

    let session = c.wait_for_session(&before)?;
    insta::assert_snapshot!("personal-input", c.input(&session, 0)?);

    // Send the explicit answer from a separate real CLI process reopening the
    // same home and reading the persisted personal reply reference.
    c.reply_via_cli(&session, "Here is your private release summary.")?;

    let posts = c.wait_for_posts(1)?;
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].conversation_id, conv_id);
    assert_eq!(
        posts[0].text.as_deref(),
        Some("Here is your private release summary.")
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/company/teams-conversations UC-TM2
#[test]
fn only_the_channel_mention_starts_a_thread_reply() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let team_aad_id = "88888888-8888-4888-8888-888888888888";
    let channel_id = "19:chan-release@thread.tacv2";
    let root_id = "1700000100000";
    let followup_id = "1700000105000";

    c.teams.set_channel_thread(
        team_aad_id,
        channel_id,
        root_id,
        json!({
            "id": root_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:01:00Z",
            "channelIdentity": { "teamId": team_aad_id, "channelId": channel_id },
            "from": { "user": { "id": USER_BOB_ID, "displayName": "Bob Example" } },
            "body": { "contentType": "html", "content": "<p>Hey office, we are checking the Q4 release checklist.</p>" },
            "mentions": [],
            "attachments": [],
        }),
        vec![json!({
            "id": followup_id,
            "replyToId": root_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:05:00Z",
            "channelIdentity": { "teamId": team_aad_id, "channelId": channel_id },
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> what is the rollout status?</p>" },
            "mentions": [{
                "id": 0,
                "mentionText": "office",
                "mentioned": { "application": { "id": APP_ID, "displayName": "office" } },
            }],
            "attachments": [],
        })],
    );

    // 1. Plain-name message without a bot mention entity is acknowledged as ignored.
    let before = c.runtime.threads();
    let unmentioned = channel_activity(
        root_id,
        ChannelThread {
            team_aad_id,
            channel_id,
            root_id,
        },
        USER_BOB_ID,
        "Bob Example",
        "Hey office, we are checking the Q4 release checklist.",
        false,
    );
    assert_eq!(c.deliver_activity(&unmentioned, Some(&jwt))?, 200);

    // 2. Mentioned follow-up starts the ONLY session and ONLY turn, carrying the
    //    earlier unmentioned message as context (proving deterministically that
    //    the unmentioned delivery started no turn).
    let mentioned = channel_activity(
        followup_id,
        ChannelThread {
            team_aad_id,
            channel_id,
            root_id,
        },
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> what is the rollout status?",
        true,
    );
    assert_eq!(c.deliver_activity(&mentioned, Some(&jwt))?, 200);

    let session = c.wait_for_session(&before)?;
    assert_eq!(c.runtime.threads().len(), 1);
    assert_eq!(c.runtime.message_count(&session), 1);
    insta::assert_snapshot!("channel-input", c.input(&session, 0)?);

    c.reply_via_cli(&session, "Rollout is on track for Thursday.")?;

    let expected_conv = format!("{channel_id};messageid={root_id}");
    let posts = c.wait_for_posts(1)?;
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].conversation_id, expected_conv);
    assert_eq!(
        posts[0].card_body_text.as_deref(),
        Some("Rollout is on track for Thursday.")
    );
    assert!(
        posts[0].card_origin_id.is_some(),
        "shared channel reply must carry Adaptive Card TextBlock origin marker"
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/company/teams-conversations UC-TM3
#[test]
fn group_question_carries_its_shared_document() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let chat_id = "19:group-ops-uc-tm3@thread.v2";
    let msg_id = "1700000205000";

    let shared_bytes = b"%PDF-1.7-SHARED-PROPOSAL-BYTES".to_vec();
    let shared_uid = "99999999-9999-4999-8999-999999999991";
    let shared_url = format!("{SHAREPOINT_ORIGIN}/personal/ada_example_com/Documents/proposal.pdf");

    c.teams
        .set_chat_members(chat_id, vec![USER_ADA_ID, USER_BOB_ID]);
    c.teams.host_file(HostedFile {
        drive_id: DRIVE_ADA_ID.to_owned(),
        item_id: "item-shared-1".to_owned(),
        unique_id: shared_uid.to_owned(),
        name: "proposal.pdf".to_owned(),
        mime_type: "application/pdf".to_owned(),
        web_url: shared_url.clone(),
        bytes: shared_bytes.clone(),
        permitted_user_ids: vec![USER_ADA_ID.to_owned(), USER_BOB_ID.to_owned()],
    });

    // Graph message carries the reference attachment even though the Bot
    // Framework notification omits `attachments`.
    c.teams.set_chat_messages(
        chat_id,
        vec![json!({
            "id": msg_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:10:00Z",
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> please review the attached doc.</p>" },
            "mentions": [{
                "id": 0,
                "mentionText": "office",
                "mentioned": { "application": { "id": APP_ID, "displayName": "office" } },
            }],
            "attachments": [{
                "id": shared_uid,
                "contentType": "reference",
                "contentUrl": shared_url,
                "name": "proposal.pdf",
            }],
        })],
    );

    let before = c.runtime.threads();
    let activity = group_chat_activity(
        msg_id,
        chat_id,
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> please review the attached doc.",
        true,
    );
    assert_eq!(c.deliver_activity(&activity, Some(&jwt))?, 200);

    let session = c.wait_for_session(&before)?;
    let input = c.input(&session, 0)?;
    insta::assert_snapshot!("group-shared-file-input", input);

    let files = c.runtime.message_attachments(&session, 0);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "proposal.pdf");
    assert_eq!(files[0].mime_type, "application/pdf");
    assert_eq!(std::fs::read(&files[0].path)?, shared_bytes);
    Ok(())
}

#[test]
fn group_question_omits_cross_audience_file_and_logs_sanitized_cause() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let chat_id = "19:group-ops-uc-tm3@thread.v2";
    let msg_id = "1700000205000";

    let shared_bytes = b"%PDF-1.7-SHARED-PROPOSAL-BYTES".to_vec();
    let restricted_bytes = b"%PDF-1.7-RESTRICTED-DO-NOT-FETCH".to_vec();
    let shared_uid = "99999999-9999-4999-8999-999999999991";
    let restricted_uid = "99999999-9999-4999-8999-999999999992";
    let shared_url = format!("{SHAREPOINT_ORIGIN}/personal/ada_example_com/Documents/proposal.pdf");
    let restricted_url =
        format!("{SHAREPOINT_ORIGIN}/personal/ada_example_com/Documents/restricted.pdf");

    c.teams
        .set_chat_members(chat_id, vec![USER_ADA_ID, USER_BOB_ID]);
    c.teams.host_file(HostedFile {
        drive_id: DRIVE_ADA_ID.to_owned(),
        item_id: "item-shared-1".to_owned(),
        unique_id: shared_uid.to_owned(),
        name: "proposal.pdf".to_owned(),
        mime_type: "application/pdf".to_owned(),
        web_url: shared_url.clone(),
        bytes: shared_bytes.clone(),
        permitted_user_ids: vec![USER_ADA_ID.to_owned(), USER_BOB_ID.to_owned()],
    });
    c.teams.host_file(HostedFile {
        drive_id: DRIVE_ADA_ID.to_owned(),
        item_id: "item-restricted-2".to_owned(),
        unique_id: restricted_uid.to_owned(),
        name: "restricted.pdf".to_owned(),
        mime_type: "application/pdf".to_owned(),
        web_url: restricted_url.clone(),
        bytes: restricted_bytes,
        permitted_user_ids: vec![USER_ADA_ID.to_owned()],
    });

    c.teams.set_chat_messages(
        chat_id,
        vec![json!({
            "id": msg_id,
            "messageType": "message",
            "createdDateTime": "2026-12-10T12:10:00Z",
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "html", "content": "<p><at id=\"0\">office</at> please review the attached docs.</p>" },
            "mentions": [{
                "id": 0,
                "mentionText": "office",
                "mentioned": { "application": { "id": APP_ID, "displayName": "office" } },
            }],
            "attachments": [
                {
                    "id": shared_uid,
                    "contentType": "reference",
                    "contentUrl": shared_url,
                    "name": "proposal.pdf",
                },
                {
                    "id": restricted_uid,
                    "contentType": "reference",
                    "contentUrl": restricted_url,
                    "name": "restricted.pdf",
                },
            ],
        })],
    );

    let before = c.runtime.threads();
    let activity = group_chat_activity(
        msg_id,
        chat_id,
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> please review the attached docs.",
        true,
    );
    assert_eq!(c.deliver_activity(&activity, Some(&jwt))?, 200);

    let session = c.wait_for_session(&before)?;
    let input = c.input(&session, 0)?;
    insta::assert_snapshot!("group-file-input", input);

    let files = c.runtime.message_attachments(&session, 0);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "proposal.pdf");

    // Reliability checklist (Issue #689): degraded restricted attachment yields
    // exactly one sanitized structured log record naming company, connector,
    // conversation, message, item, and distinguishing cause with zero secrets/URLs.
    let home = c.home();
    let stored_conversation: String = instrukt_core::state_db::StateRead::open(&home)?
        .ok_or_else(|| anyhow::anyhow!("missing state db"))?
        .conn()
        .query_row(
            "SELECT conversation FROM conversation_turns WHERE message = ?1",
            [msg_id],
            |r| r.get(0),
        )?;
    let run_log = std::fs::read_to_string(c.env.log_dir().join("run.log"))?;
    let degraded_lines: Vec<BTreeMap<String, String>> = run_log
        .lines()
        .map(parse_logfmt_fields)
        .filter(|fields| {
            fields.get("event").map(String::as_str) == Some("conversation_attachment_not_delivered")
        })
        .collect();
    assert_eq!(degraded_lines.len(), 1, "expected one degraded log record");
    let record = &degraded_lines[0];
    assert_eq!(record.get("conversation"), Some(&stored_conversation));
    let mut normalized_record = BTreeMap::new();
    for key in [
        "event",
        "company",
        "connector",
        "msg",
        "attachment",
        "cause",
    ] {
        if let Some(val) = record.get(key) {
            normalized_record.insert(key, val.as_str());
        }
    }
    insta::assert_snapshot!(
        "group-degraded-attachment-log",
        serde_json::to_string_pretty(&normalized_record)?
    );
    assert!(!run_log.contains("preauth-token"));
    assert!(!run_log.contains("synthetic-graph-access-token"));
    assert!(!run_log.contains("RESTRICTED-DO-NOT-FETCH"));
    assert!(!run_log.contains(&restricted_url));
    Ok(())
}

// spec: project/instrukt/spec/feature/company/teams-conversations UC-TM4
#[test]
fn designated_group_member_is_an_administrator() -> anyhow::Result<()> {
    let c = TeamsCompany::start(true)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;

    let before = c.runtime.threads();
    let ada_conv = "a:1personal-ada-uc-tm4";
    let ada_activity = personal_activity(
        &next_activity_id("pm-ada"),
        ada_conv,
        USER_ADA_ID,
        "Ada Example",
        "Run the monthly audit.",
    );
    assert_eq!(c.deliver_activity(&ada_activity, Some(&jwt))?, 200);

    let session = c.wait_for_session(&before)?;
    insta::assert_snapshot!("administrator-input", c.input(&session, 0)?);
    Ok(())
}

#[test]
fn non_admin_member_is_refused_under_admins_only() -> anyhow::Result<()> {
    let c = TeamsCompany::start(true)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;

    let bob_conv = "a:1personal-bob-uc-tm4";
    let bob_activity = personal_activity(
        &next_activity_id("pm-bob"),
        bob_conv,
        USER_BOB_ID,
        "Bob Example",
        "Change the company configuration.",
    );
    assert_eq!(c.deliver_activity(&bob_activity, Some(&jwt))?, 200);
    let refusal_posts = c.wait_for_posts(1)?;
    assert_eq!(refusal_posts.len(), 1);
    assert_eq!(refusal_posts[0].conversation_id, bob_conv);
    assert!(
        c.runtime.threads().is_empty(),
        "non-admin member must not start a session under admins_only"
    );
    Ok(())
}

#[test]
fn healthy_idle_teams_connector_makes_zero_microsoft_calls() -> anyhow::Result<()> {
    let mut c = TeamsCompany::start(false)?;
    let home = c.home();
    let runner_state = instrukt_runner::state::RunnerState::new(&home);
    let before_wakeup = instrukt_runner::ticks::last_wakeup(&runner_state)?;
    let wire_after_startup = c.teams.total_wire_requests();
    c.clock.advance(60);
    wait_condition(
        "runner observes advanced clock and records new wake-up",
        Duration::from_secs(15),
        || {
            instrukt_runner::ticks::last_wakeup(&runner_state)
                .ok()
                .flatten()
                > before_wakeup
        },
    )?;
    let here = c.env.path("");
    let status_out = c.env.run(&here, ["status", "--json"]).success();
    let status_json: serde_json::Value = serde_json::from_slice(&status_out.get_output().stdout)?;
    assert!(status_json.is_object());
    assert_eq!(
        c.teams.total_wire_requests(),
        wire_after_startup,
        "healthy idle Teams connector must make zero Microsoft calls"
    );
    Ok(())
}

#[test]
fn unsigned_delivery_is_refused_without_starting_session() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let unsigned_activity = personal_activity(
        &next_activity_id("unauth"),
        "a:1personal-unauth",
        USER_ADA_ID,
        "Ada Example",
        "Unauthorized attempt",
    );
    assert_eq!(c.deliver_activity(&unsigned_activity, None)?, 401);
    assert!(c.runtime.threads().is_empty());
    Ok(())
}

#[test]
fn wrong_audience_delivery_is_refused_without_starting_session() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let activity = personal_activity(
        &next_activity_id("wrong-aud"),
        "a:1personal-wrong-aud",
        USER_ADA_ID,
        "Ada Example",
        "Wrong audience attempt",
    );
    let wrong_jwt = c
        .teams
        .sign_bot_jwt("99999999-9999-4999-8999-999999999999")?;
    assert_eq!(c.deliver_activity(&activity, Some(&wrong_jwt))?, 401);
    assert!(c.runtime.threads().is_empty());
    Ok(())
}

#[test]
fn microsoft_call_cost_budgets_match_wire_totals_for_intake_standing_and_retries()
-> anyhow::Result<()> {
    let mut c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;

    // Cold intake fetches OpenID + JWKS (2 calls), then warm ignored activity costs 0 calls.
    let ignored_activity = json!({
        "type": "conversationUpdate",
        "id": next_activity_id("ign"),
        "timestamp": "2026-12-10T12:10:00Z",
        "serviceUrl": "https://smba.trafficmanager.net/emea/",
        "channelId": "msteams",
        "recipient": { "id": BOT_ID, "name": "office" },
        "conversation": {
            "id": "a:1personal-ada-cost",
            "conversationType": "personal",
            "tenantId": "11111111-1111-4111-8111-111111111111",
        },
        "channelData": { "tenant": { "id": "11111111-1111-4111-8111-111111111111" } },
    });
    assert_eq!(c.deliver_activity(&ignored_activity, Some(&jwt))?, 200);
    let wire_after_cold_jwks = c.teams.total_wire_requests();
    assert_eq!(c.deliver_activity(&ignored_activity, Some(&jwt))?, 200);
    assert_eq!(
        c.teams.total_wire_requests(),
        wire_after_cold_jwks,
        "warm ignored Teams activity must cost zero Microsoft calls"
    );

    let ingress_count = c.wait_for_caller_count("ingress.teams", 2)?;
    assert_eq!(ingress_count, 2);

    // Admitted personal question + failed-then-succeeded CLI reply.
    let before = c.runtime.threads();
    let question = personal_activity(
        &next_activity_id("pm-cost"),
        "a:1personal-ada-cost",
        USER_ADA_ID,
        "Ada Example",
        "Budget check question.",
    );
    assert_eq!(c.deliver_activity(&question, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;

    c.teams.fail_next_once("/emea/v3/conversations/");
    let native = c.runtime.native_id(&session);
    crate::fixtures::conversing::wait_for_binding(&c.env, &native);
    let here = c.env.path("");
    c.env
        .instrukt(&here)
        .env("T3CODE_THREAD_ID", &native)
        .args(["company", "reply", "--text", "-"])
        .write_stdin("First attempt fails with 503.")
        .assert()
        .failure();

    c.reply_via_cli(&session, "Second attempt succeeds.")?;
    let _ = c.wait_for_posts(1)?;

    // Advance clock by one runner wake interval so `instrukt run` flushes its meter.
    c.clock.advance(2);

    let expected_wire = i64::try_from(c.teams.total_wire_requests())?;
    wait_condition(
        "all Microsoft callers handed over to outside_call_counts",
        Duration::from_secs(15),
        || {
            c.outside_call_totals()
                .ok()
                .map(|m| m.values().sum::<i64>())
                .unwrap_or(0)
                >= expected_wire
        },
    )?;
    let totals = c.outside_call_totals()?;
    assert_eq!(totals.values().sum::<i64>(), expected_wire);
    assert_eq!(totals.get("ingress.teams").copied().unwrap_or(0), 2);
    assert!(totals.get("connector.teams").copied().unwrap_or(0) >= 5);
    assert_eq!(totals.get("company.reply").copied().unwrap_or(0), 4);
    Ok(())
}

#[test]
fn secret_rotation_and_independent_restart_preserve_reply_delivery() -> anyhow::Result<()> {
    let mut c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let conv_id = "a:1personal-ada-restart";

    let before = c.runtime.threads();
    let q1 = personal_activity(
        &next_activity_id("pm-restart"),
        conv_id,
        USER_ADA_ID,
        "Ada Example",
        "Hold this turn across restart and rotation.",
    );
    assert_eq!(c.deliver_activity(&q1, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    let native = c.runtime.native_id(&session);
    crate::fixtures::conversing::wait_for_binding(&c.env, &native);

    let here = c.env.path("");
    let rotated_secret = "rotated-synthetic-teams-bot-secret-v2";
    c.env
        .instrukt(&here)
        .args(["secrets", "set", "TEAMS_APP_SECRET", "--company", "acme"])
        .write_stdin(rotated_secret)
        .assert()
        .success();
    c.restart_processes()?;

    c.reply_via_cli(&session, "Answered after restart and rotation.")?;
    let posts = c.wait_for_posts(1)?;
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].conversation_id, conv_id);
    assert_eq!(
        posts[0].text.as_deref(),
        Some("Answered after restart and rotation.")
    );

    for entry in std::fs::read_dir(c.env.log_dir())? {
        let content = std::fs::read_to_string(entry?.path())?;
        assert!(!content.contains(rotated_secret));
        assert!(!content.contains("synthetic-teams-bot-secret"));
    }
    Ok(())
}

#[test]
fn route_withdrawal_rejects_new_deliveries() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let conv_id = "a:1personal-ada-withdraw-in";

    let global_path = c.home().global_config();
    let global_yaml = std::fs::read_to_string(&global_path)?;
    let stripped = global_yaml
        .split("  conversations:\n")
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing conversations section"))?;
    std::fs::write(&global_path, stripped)?;

    let after_withdraw = personal_activity(
        &next_activity_id("pm-after-withdraw"),
        conv_id,
        USER_ADA_ID,
        "Ada Example",
        "Should be rejected after withdrawal.",
    );
    assert_eq!(c.deliver_activity(&after_withdraw, Some(&jwt))?, 404);
    assert!(c.runtime.threads().is_empty());
    Ok(())
}

#[test]
fn route_withdrawal_refuses_outbound_replies() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let conv_id = "a:1personal-ada-withdraw-out";

    let before = c.runtime.threads();
    let q1 = personal_activity(
        &next_activity_id("pm-before-withdraw"),
        conv_id,
        USER_ADA_ID,
        "Ada Example",
        "Turn before route withdrawal.",
    );
    assert_eq!(c.deliver_activity(&q1, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    let native = c.runtime.native_id(&session);
    crate::fixtures::conversing::wait_for_binding(&c.env, &native);

    let global_path = c.home().global_config();
    let global_yaml = std::fs::read_to_string(&global_path)?;
    let stripped = global_yaml
        .split("  conversations:\n")
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing conversations section"))?;
    std::fs::write(&global_path, stripped)?;

    let here = c.env.path("");
    let refused = c
        .env
        .instrukt(&here)
        .env("T3CODE_THREAD_ID", &native)
        .args(["company", "reply", "--text", "-"])
        .write_stdin("Must be refused after withdrawal.")
        .assert()
        .failure();
    insta::assert_snapshot!(
        "teams-reply-after-route-withdrawal",
        c.env.normalized_stderr(&refused)
    );
    assert_eq!(
        c.teams.posts().len(),
        0,
        "no reply may be posted after route withdrawal"
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/company/teams-conversations UC-TM5
#[test]
fn a_mention_added_to_the_last_reply_of_a_thread_reaches_the_agent_once() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let team_aad_id = "88888888-8888-4888-8888-888888888888";
    let channel_id = "19:chan-release@thread.tacv2";
    let root_id = "1796904060000";
    let reply_id = "1796904240000";
    let other_root_id = "1796904270000";
    let written = |id: &str, root: Option<&str>, at: &str, user: &str, text: &str| {
        json!({
            "id": id,
            "replyToId": root,
            "messageType": "message",
            "createdDateTime": at,
            "channelIdentity": { "teamId": team_aad_id, "channelId": channel_id },
            "from": { "user": { "id": user, "displayName": "Member" } },
            "body": { "contentType": "text", "content": text },
            "mentions": [],
            "attachments": [],
        })
    };
    let mut reply = written(
        reply_id,
        Some(root_id),
        "2026-12-10T12:04:00Z",
        USER_ADA_ID,
        "office what is the rollout status?",
    );
    reply["lastEditedDateTime"] = json!("2026-12-10T12:05:00Z");
    reply["mentions"] = json!([{
        "id": 0,
        "mentionText": "office",
        "mentioned": { "application": { "id": APP_ID, "displayName": "office" } },
    }]);
    c.teams.set_channel_thread(
        team_aad_id,
        channel_id,
        root_id,
        written(
            root_id,
            None,
            "2026-12-10T12:01:00Z",
            USER_BOB_ID,
            "The release checklist is ready.",
        ),
        vec![reply],
    );
    // Another thread, begun and answered between the reply and its edit.
    c.teams.set_channel_thread(
        team_aad_id,
        channel_id,
        other_root_id,
        written(
            other_root_id,
            None,
            "2026-12-10T12:04:30Z",
            USER_BOB_ID,
            "Who has lunch duty?",
        ),
        vec![written(
            "1796904285000",
            Some(other_root_id),
            "2026-12-10T12:04:45Z",
            USER_BOB_ID,
            "I do.",
        )],
    );
    let activity = |text: &str, mention_bot: bool| {
        channel_activity(
            reply_id,
            ChannelThread {
                team_aad_id,
                channel_id,
                root_id,
            },
            USER_ADA_ID,
            "Ada Example",
            text,
            mention_bot,
        )
    };

    let before = c.runtime.threads();
    let mentioned = edited(
        activity("<at>office</at> what is the rollout status?", true),
        "2026-12-10T12:05:00Z",
    );
    assert_eq!(c.deliver_activity(&mentioned, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    insta::assert_snapshot!("edited-reply-input", c.input(&session, 0)?);
    c.reply_via_cli(&session, "Rollout is on track for Thursday.")?;
    c.wait_for_posts(1)?;

    for at in ["2026-12-10T12:06:00Z", "2026-12-10T12:07:00Z"] {
        let unmentioned = edited(activity("never mind", false), at);
        assert_eq!(c.deliver_activity(&unmentioned, Some(&jwt))?, 200);
    }
    // A new mention in the thread is handled after both edits.
    c.teams.set_channel_thread(
        team_aad_id,
        channel_id,
        root_id,
        written(
            root_id,
            None,
            "2026-12-10T12:01:00Z",
            USER_BOB_ID,
            "The release checklist is ready.",
        ),
        vec![{
            let mut asked = written(
                "1796904480000",
                Some(root_id),
                "2026-12-10T12:08:00Z",
                USER_ADA_ID,
                "office who signs off?",
            );
            asked["mentions"] = json!([{
                "id": 0,
                "mentionText": "office",
                "mentioned": { "application": { "id": APP_ID, "displayName": "office" } },
            }]);
            asked
        }],
    );
    let mut asked = activity("<at>office</at> who signs off?", true);
    asked["id"] = json!("1796904480000");
    asked["timestamp"] = json!("2026-12-10T12:08:00Z");
    assert_eq!(c.deliver_activity(&asked, Some(&jwt))?, 200);
    wait_condition("the new mention", Duration::from_secs(45), || {
        c.runtime.message_count(&session) == 2
    })?;

    let conversation = format!("{channel_id};messageid={root_id}");
    let posts: Vec<(String, Option<String>)> = c
        .teams
        .posts()
        .into_iter()
        .map(|post| (post.conversation_id, post.card_body_text.or(post.text)))
        .collect();
    assert_eq!(
        posts,
        [
            (
                conversation.clone(),
                Some("Rollout is on track for Thursday.".to_owned())
            ),
            (conversation, Some(EDIT_AFTER_ACCEPTANCE.to_owned())),
        ]
    );
    assert_eq!(c.runtime.threads().len(), 1);
    Ok(())
}

/// Where each post went, with what its card says.
fn posted(c: &TeamsCompany) -> String {
    let lines: Vec<String> = c
        .teams
        .posts()
        .iter()
        .map(|post| {
            let text = post.card_body_text.as_deref().or(post.text.as_deref());
            format!("{}: {}", post.conversation_id, text.unwrap_or_default())
        })
        .collect();
    lines.join("\n")
}

/// What a command that had to be refused said.
fn refusal(outcome: Result<String, String>) -> anyhow::Result<String> {
    match outcome {
        Err(cause) => Ok(cause),
        Ok(output) => anyhow::bail!("expected a refusal, got: {output}"),
    }
}

// spec: project/instrukt/spec/feature/company/teams-conversations UC-TM6
#[test]
fn a_colleague_who_never_wrote_is_reached_in_their_personal_chat_only() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let chat = "a:1personal-bob";
    c.teams.install_for(USER_BOB_ID, chat);
    c.teams.grant_personal_history(true);

    let send = |to: &str| c.company(None, &["message", "--to", to, "--text", "Van is ready."]);
    let refused = [
        refusal(send("ada@example.com")?)?,
        refusal(send("guest@outside.example")?)?,
    ];
    insta::assert_snapshot!("outreach-unreachable-colleagues", refused.join("\n"));
    assert!(c.teams.posts().is_empty());

    send("Bob@Example.com")?.map_err(anyhow::Error::msg)?;
    insta::assert_snapshot!(posted(&c), @"a:1personal-bob: Van is ready.");

    let before = c.runtime.threads();
    let answer = personal_activity("bob-1", chat, USER_BOB_ID, "Bob Example", "Which one?");
    c.teams.record_personal_message(USER_BOB_ID, &answer);
    assert_eq!(c.deliver_activity(&answer, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    insta::assert_snapshot!("outreach-answered-input", c.input(&session, 0)?);
    Ok(())
}

// spec: project/instrukt/spec/feature/company/teams-conversations UC-TM7
#[test]
fn a_message_goes_to_the_one_channel_or_thread_it_names() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let sales = "88888888-8888-4888-8888-888888888801";
    let workshop = "88888888-8888-4888-8888-888888888802";
    for (team_id, team_name, channel_id) in [
        (sales, "Sales", "19:sales@thread.tacv2"),
        (workshop, "Workshop", "19:workshop@thread.tacv2"),
    ] {
        c.teams.add_channel(TeamChannel {
            team_id,
            team_name,
            channel_id,
            name: "General",
        });
    }
    c.teams
        .add_team_without_app("88888888-8888-4888-8888-888888888803", "Board");
    c.teams.set_channel_thread(
        workshop,
        "19:workshop@thread.tacv2",
        "1700",
        json!({ "id": "1700", "messageType": "message", "createdDateTime": "2026-12-10T12:01:00Z" }),
        vec![],
    );

    insta::assert_snapshot!(
        c.company(None, &["channels"])?.map_err(anyhow::Error::msg)?,
        @r"
    #Sales/General (public, 19:sales@thread.tacv2)
    #Workshop/General (public, 19:workshop@thread.tacv2)
    "
    );
    let send = |to: &str| c.company(None, &["message", "--to", to, "--text", "Stock is in."]);
    let mut refused = Vec::new();
    for to in [
        "#General",
        "#Board/General",
        "19:workshop@thread.tacv2;messageid=1699",
    ] {
        refused.push(refusal(send(to)?)?);
    }
    insta::assert_snapshot!("outreach-unreachable-channels", refused.join("\n"));
    assert!(c.teams.posts().is_empty());

    send("#workshop/general")?.map_err(anyhow::Error::msg)?;
    send("19:workshop@thread.tacv2;messageid=1700")?.map_err(anyhow::Error::msg)?;
    insta::assert_snapshot!(posted(&c), @r"
    19:workshop@thread.tacv2: Stock is in.
    19:workshop@thread.tacv2;messageid=1700: Stock is in.
    ");
    Ok(())
}

/// The shared question-and-answer contract holds on Teams across processes: one
/// asks, another learns who waits, and a first message is sent once.
#[test]
fn a_question_comes_back_and_a_greeting_is_sent_once() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let (ada, bob) = ("a:1personal-ada", "a:1personal-bob");
    c.teams.install_for(USER_ADA_ID, ada);
    c.teams.install_for(USER_BOB_ID, bob);

    let before = c.runtime.threads();
    let ask = personal_activity(
        "ada-1",
        ada,
        USER_ADA_ID,
        "Ada Example",
        "Ask Bob who is off.",
    );
    c.teams.record_personal_message(USER_ADA_ID, &ask);
    assert_eq!(c.deliver_activity(&ask, Some(&jwt))?, 200);
    let asking = c.wait_for_session(&before)?;

    let question = [
        "message",
        "--to",
        "bob@example.com",
        "--text",
        "Who is off?",
        "--reply-to-me",
    ];
    let greeting = [
        "message",
        "--to",
        "bob@example.com",
        "--text",
        "Hello Bob.",
        "--first",
    ];
    let mut refused = vec![
        refusal(c.company(Some(&asking), &question)?)?,
        refusal(c.company(Some(&asking), &greeting)?)?,
    ];
    assert!(c.teams.posts().is_empty());

    c.teams.grant_personal_history(true);
    c.company(Some(&asking), &greeting)?
        .map_err(anyhow::Error::msg)?;
    refused.push(refusal(c.company(Some(&asking), &greeting)?)?);
    c.company(Some(&asking), &question)?
        .map_err(anyhow::Error::msg)?;
    insta::assert_snapshot!("outreach-personal-refusals", refused.join("\n"));
    insta::assert_snapshot!(posted(&c), @r"
    a:1personal-bob: Hello Bob.
    a:1personal-bob: Who is off?
    ");

    let before = c.runtime.threads();
    let answer = personal_activity("bob-1", bob, USER_BOB_ID, "Bob Example", "Only Kim.");
    c.teams.record_personal_message(USER_BOB_ID, &answer);
    assert_eq!(c.deliver_activity(&answer, Some(&jwt))?, 200);
    let answering = c.wait_for_session(&before)?;
    insta::assert_snapshot!(
        "outreach-question-answered-input",
        c.input(&answering, 0)?.replace(&asking, "[ASKING]")
    );

    // Members are listed with their addresses, the guest left out.
    insta::assert_snapshot!(
        c.company(Some(&asking), &["members"])?.map_err(anyhow::Error::msg)?,
        @r"
    Ada Example <ada@example.com> (admin)
    Bob Example <bob@example.com>
    "
    );
    Ok(())
}

/// A requested reaction goes on the one message a member means, by its id in the
/// thread at hand or by a link into another one, as the bot's own.
#[test]
fn a_reaction_goes_on_the_one_message_that_was_meant() -> anyhow::Result<()> {
    let c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let team_aad_id = "88888888-8888-4888-8888-888888888888";
    let channel_id = "19:chan-release@thread.tacv2";
    let (root_id, reply_id, asked_id) = ("1796904060000", "1796904240000", "1796904300000");
    let (other_root_id, other_reply_id) = ("1796900000000", "1796900060000");
    c.teams.add_channel(TeamChannel {
        team_id: team_aad_id,
        team_name: "Product",
        channel_id,
        name: "Release",
    });
    let written = |id: &str, root: Option<&str>, at: &str, text: &str| {
        json!({
            "id": id,
            "replyToId": root,
            "messageType": "message",
            "createdDateTime": at,
            "channelIdentity": { "teamId": team_aad_id, "channelId": channel_id },
            "from": { "user": { "id": USER_ADA_ID, "displayName": "Ada Example" } },
            "body": { "contentType": "text", "content": text },
            "mentions": [],
            "attachments": [],
        })
    };
    let mut asked = written(
        asked_id,
        Some(root_id),
        "2026-12-10T12:05:00Z",
        "office check off the lunch",
    );
    asked["mentions"] = json!([{
        "id": 0,
        "mentionText": "office",
        "mentioned": { "application": { "id": APP_ID, "displayName": "office" } },
    }]);
    c.teams.set_channel_thread(
        team_aad_id,
        channel_id,
        root_id,
        written(root_id, None, "2026-12-10T12:01:00Z", "Before Friday:"),
        vec![
            written(
                reply_id,
                Some(root_id),
                "2026-12-10T12:04:00Z",
                "Order lunch.",
            ),
            asked,
        ],
    );
    c.teams.set_channel_thread(
        team_aad_id,
        channel_id,
        other_root_id,
        written(other_root_id, None, "2026-12-10T11:00:00Z", "Next week:"),
        vec![],
    );
    let thread = format!("{channel_id};messageid={root_id}");
    let other_thread = format!("{channel_id};messageid={other_root_id}");
    for (conversation, message) in [
        (&thread, root_id),
        (&thread, reply_id),
        (&thread, asked_id),
        (&other_thread, other_root_id),
        (&other_thread, other_reply_id),
    ] {
        c.teams.add_message(conversation, message);
    }

    let before = c.runtime.threads();
    let asking = channel_activity(
        asked_id,
        ChannelThread {
            team_aad_id,
            channel_id,
            root_id,
        },
        USER_ADA_ID,
        "Ada Example",
        "<at>office</at> check off the lunch",
        true,
    );
    assert_eq!(c.deliver_activity(&asking, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    // The agent sees the reply's own id.
    assert!(c.input(&session, 0)?.contains(reply_id));

    let react = |args: &[&str]| c.company(Some(&session), &[&["react"], args].concat());
    let by_id = ["--message", reply_id];
    let placed = react(&by_id)?.map_err(anyhow::Error::msg)?;
    let link = format!(
        "https://teams.microsoft.com/l/message/{channel_id}/{other_reply_id}?tenantId={TENANT_ID}&groupId={team_aad_id}&parentMessageId={other_root_id}&teamName=Product&channelName=Release&createdTime={other_reply_id}"
    );
    let linked =
        react(&["--link", &link, "--reaction", "like", "--json"])?.map_err(anyhow::Error::msg)?;
    let again = react(&by_id)?.map_err(anyhow::Error::msg)?;
    insta::assert_snapshot!("reaction-placed", [placed, linked, again].join("\n"));
    let both = c.teams.reactions();
    insta::assert_snapshot!(both.join("\n"), @r"
    19:chan-release@thread.tacv2;messageid=1796904060000 1796904240000 2705_whiteheavycheckmark
    19:chan-release@thread.tacv2;messageid=1796900000000 1796900060000 like
    ");

    let refused = [
        refusal(react(&["--message", "1796904299999"])?)?,
        refusal(react(&[
            "--link",
            &link.replace(TENANT_ID, "99999999-9999-4999-8999-999999999999"),
        ])?)?,
    ];
    insta::assert_snapshot!("reaction-refused", refused.join("\n"));
    assert_eq!(c.teams.reactions(), both);
    assert!(c.teams.posts().is_empty(), "a reaction is no reply");
    Ok(())
}

/// An operator who never wrote to the bot is alerted in their personal chat.
#[test]
fn an_operator_alert_reaches_an_administrator_who_never_wrote() -> anyhow::Result<()> {
    let mut c = TeamsCompany::start(false)?;
    c.teams.install_for(USER_ADA_ID, "a:1personal-ada");
    c.alert_through("ada@example.com")?;
    let here = c.env.path("");
    c.env
        .instrukt(&here)
        .args([
            "events",
            "alert",
            "--episode",
            "disk",
            "--summary",
            "Disk is almost full",
        ])
        .assert()
        .success();
    let posts = c.wait_for_posts(1)?;
    assert_eq!(posts[0].conversation_id, "a:1personal-ada");
    insta::assert_snapshot!(
        "outreach-operator-alert",
        posts[0].text.as_deref().unwrap_or_default()
    );
    Ok(())
}
