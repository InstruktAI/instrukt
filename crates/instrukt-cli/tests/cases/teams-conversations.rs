//! End-to-end Microsoft Teams conversation journeys (`UC-TM1..UC-TM4`),
//! runtime-input snapshots, receiver refusal boundaries, and Microsoft call
//! cost verification through the real `instrukt` binary (`webhooks serve`,
//! `run`, `company reply`, and `status`) against the loopback `FakeTeams`
//! Microsoft boundary.

use std::time::Duration;

use serde_json::json;

use crate::fixtures::teams::{
    ADMIN_GROUP_ID, APP_ID, BOT_ID, ChannelThread, DRIVE_ADA_ID, HostedFile, SHAREPOINT_ORIGIN,
    TeamsCompany, USER_ADA_ID, USER_BOB_ID, channel_activity, group_chat_activity,
    next_activity_id, personal_activity, wait_condition,
};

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
    let delivered = c.input(&session, 0)?;
    assert!(delivered.contains("direct=true"));
    assert!(delivered.contains("Can you summarize today's release notes?"));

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
    assert!(
        posts.iter().all(|p| p.conversation_id == conv_id),
        "private reply must never fall back to any other recipient"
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

    // 1. Plain-name message without a bot mention entity starts no turn.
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
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        c.runtime.threads().is_empty(),
        "plain-name channel message without bot mention must start no turn"
    );

    // 2. Mentioned follow-up starts one turn carrying the earlier thread discussion.
    let before = c.runtime.threads();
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
        // Only Ada has read access; Bob is in the chat roster, so cross-audience coverage fails!
        permitted_user_ids: vec![USER_ADA_ID.to_owned()],
    });

    // Graph message carries both reference attachments even though the Bot
    // Framework notification omits `attachments`.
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

    // Inspect actual delivered turn files on disk.
    let files = c.runtime.message_attachments(&session, 0);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "proposal.pdf");
    assert_eq!(files[0].mime_type, "application/pdf");
    assert_eq!(std::fs::read(&files[0].path)?, shared_bytes);
    assert!(
        !c.teams.redirect_leaked_credentials(),
        "SharePoint redirect fetch must never forward Authorization or Cookie headers"
    );

    // Reliability checklist (Issue #689): degraded restricted attachment yields
    // exactly one sanitized cause record on the real operator log surface with
    // zero protected URLs, tokens, or raw bytes.
    assert!(!input.contains("preauth-token"));
    assert!(!input.contains("synthetic-graph-access-token"));
    assert!(!input.contains("RESTRICTED-DO-NOT-FETCH"));
    let run_log = std::fs::read_to_string(c.env.log_dir().join("run.log"))?;
    let degraded_lines: Vec<&str> = run_log
        .lines()
        .filter(|line| line.contains("event=conversation_attachment_not_delivered"))
        .collect();
    assert_eq!(
        degraded_lines.len(),
        1,
        "expected exactly one degraded attachment log record for restricted.pdf, got: {degraded_lines:?}"
    );
    let record = degraded_lines[0];
    assert!(record.contains("company=acme"), "record={record}");
    assert!(record.contains("connector=teams"), "record={record}");
    assert!(
        record.contains("conversation=") && record.contains(chat_id),
        "record={record}"
    );
    assert!(record.contains(msg_id), "record={record}");
    assert!(record.contains(restricted_uid), "record={record}");
    assert!(
        record.contains("cause=fetch_not_permitted"),
        "record={record}"
    );
    assert!(!run_log.contains("preauth-token"));
    assert!(!run_log.contains("synthetic-graph-access-token"));
    assert!(!run_log.contains("RESTRICTED-DO-NOT-FETCH"));
    assert!(!run_log.contains(&restricted_url));

    c.reply_via_cli(&session, "Reviewed proposal.pdf.")?;
    let posts = c.wait_for_posts(1)?;
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].conversation_id, chat_id);
    Ok(())
}

// spec: project/instrukt/spec/feature/company/teams-conversations UC-TM4
#[test]
fn designated_group_member_is_an_administrator() -> anyhow::Result<()> {
    let c = TeamsCompany::start(true)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;

    // 1. Non-admin full member (Bob, not in ADMIN_GROUP_ID) is refused under admins_only.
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

    // 2. Full member belonging to designated ADMIN_GROUP_ID (not a team owner)
    //    is admitted as administrator at the delivered speaker boundary.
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
    let input = c.input(&session, 0)?;
    assert!(input.contains("admin=true"));
    insta::assert_snapshot!("administrator-input", input);

    // Confirm startup validated the configured admin group ID.
    let counts = c.teams.wire_counts();
    assert!(
        counts
            .keys()
            .any(|k| k.contains(&format!("/v1.0/groups/{ADMIN_GROUP_ID}"))),
        "startup check_permissions must verify configured admin_group_ids"
    );
    let _ = BOT_ID;
    Ok(())
}

#[test]
fn microsoft_call_cost_budgets_and_receiver_refusals_match_spec() -> anyhow::Result<()> {
    let mut c = TeamsCompany::start(false)?;

    // 1. Healthy idle connector makes zero additional Microsoft calls.
    let wire_after_startup = c.teams.total_wire_requests();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        c.teams.total_wire_requests(),
        wire_after_startup,
        "healthy idle Teams connector must make zero Microsoft calls"
    );

    // 2. Unsigned request is refused HTTP 401 without starting any session.
    let unsigned_activity = personal_activity(
        &next_activity_id("unauth"),
        "a:1personal-unauth",
        USER_ADA_ID,
        "Ada Example",
        "Unauthorized attempt",
    );
    assert_eq!(c.deliver_activity(&unsigned_activity, None)?, 401);
    assert!(c.runtime.threads().is_empty());

    // 3. Wrong-audience JWT (different bot app_id) is refused HTTP 401.
    let wrong_jwt = c
        .teams
        .sign_bot_jwt("99999999-9999-4999-8999-999999999999")?;
    assert_eq!(
        c.deliver_activity(&unsigned_activity, Some(&wrong_jwt))?,
        401
    );
    assert!(c.runtime.threads().is_empty());

    // 4. Cold intake fetches OpenID + JWKS (2 calls), then warm ignored
    //    activity costs 0 Microsoft calls.
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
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
    // Warm ignored activity must cost 0 wire calls!
    let wire_after_cold_jwks = c.teams.total_wire_requests();
    assert_eq!(c.deliver_activity(&ignored_activity, Some(&jwt))?, 200);
    assert_eq!(
        c.teams.total_wire_requests(),
        wire_after_cold_jwks,
        "warm ignored Teams activity must cost zero Microsoft calls"
    );

    // Receiver hands over ingress.teams counts while still running.
    let ingress_count = c.wait_for_caller_count("ingress.teams", 2)?;
    assert_eq!(
        ingress_count, 2,
        "cold OpenID + JWKS refresh must record exactly 2 charged calls under ingress.teams"
    );

    // 5. Admitted personal question + failed-then-succeeded CLI reply:
    //    verify failed wire attempt is charged alongside successful calls.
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

    // Inject one 503 failure on Bot Connector send so one-shot CLI reply fails
    // once (still charging its token + failed send attempt), then succeeds.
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

    // Advance the test clock by one runner wake interval so `instrukt run`
    // flushes its `connector.teams` meter while BOTH `run` and `webhooks serve`
    // remain live.
    c.clock.advance(2);

    // Verify per-caller totals in outside_call_counts match independent wire total.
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
    assert_eq!(
        totals.values().sum::<i64>(),
        expected_wire,
        "sum of charged per-caller outside_call_counts ({totals:?}) must equal FakeTeams wire count ({expected_wire}); wire_counts={:?}",
        c.teams.wire_counts()
    );
    assert_eq!(totals.get("ingress.teams").copied().unwrap_or(0), 2);
    assert!(
        totals.get("connector.teams").copied().unwrap_or(0) >= 5,
        "connector.teams must account for startup tokens/group check + per-question standing reads, got {totals:?}"
    );
    assert_eq!(
        totals.get("company.reply").copied().unwrap_or(0),
        4,
        "two one-shot CLI reply invocations (failed 503 + succeeded 200) must charge 2 token exchanges + 2 sends = 4 calls, got {totals:?}"
    );
    assert_eq!(
        totals.values().sum::<i64>(),
        expected_wire,
        "sum of charged per-caller outside_call_counts must exactly equal FakeTeams wire request count"
    );

    // 6. Real `instrukt status --json` command succeeds and exposes live status.
    let status_out = c.env.run(&here, ["status", "--json"]).success();
    let status_json: serde_json::Value = serde_json::from_slice(&status_out.get_output().stdout)?;
    assert!(status_json.is_object());
    Ok(())
}

#[test]
fn route_withdrawal_secret_rotation_and_independent_restart_preserve_boundaries()
-> anyhow::Result<()> {
    let mut c = TeamsCompany::start(false)?;
    let jwt = c.teams.sign_bot_jwt(APP_ID)?;
    let conv_id = "a:1personal-ada-lifecycle";

    // 1. Deliver a personal question and wait for the session to start.
    let before = c.runtime.threads();
    let q1 = personal_activity(
        &next_activity_id("pm-life"),
        conv_id,
        USER_ADA_ID,
        "Ada Example",
        "Hold this turn across restart and withdrawal.",
    );
    assert_eq!(c.deliver_activity(&q1, Some(&jwt))?, 200);
    let session = c.wait_for_session(&before)?;
    let native = c.runtime.native_id(&session);
    crate::fixtures::conversing::wait_for_binding(&c.env, &native);

    // 2. Restart BOTH `instrukt run` and `instrukt webhooks serve` independently
    //    on the same home, and rotate `TEAMS_APP_SECRET` in company `secrets.env`.
    let here = c.env.path("");
    let rotated_secret = "rotated-synthetic-teams-bot-secret-v2";
    c.env
        .instrukt(&here)
        .args(["secrets", "set", "TEAMS_APP_SECRET", "--company", "acme"])
        .write_stdin(rotated_secret)
        .assert()
        .success();
    c.restart_processes()?;

    // 3. Reply after secret rotation and independent restart succeeds cleanly
    //    using the persisted reply reference and rotated credential.
    c.reply_via_cli(&session, "Answered after restart and rotation.")?;
    let posts = c.wait_for_posts(1)?;
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].conversation_id, conv_id);
    assert_eq!(
        posts[0].text.as_deref(),
        Some("Answered after restart and rotation.")
    );

    // 4. Start a second turn, then withdraw the route from global `instrukt.yaml`
    //    during work: new deliveries return HTTP 404 AND outbound `company reply`
    //    refuses to post after route withdrawal (zero posts sent after withdrawal).
    let q2 = personal_activity(
        &next_activity_id("pm-before-withdraw"),
        conv_id,
        USER_ADA_ID,
        "Ada Example",
        "Second turn before route withdrawal.",
    );
    assert_eq!(c.deliver_activity(&q2, Some(&jwt))?, 200);
    wait_condition("second turn delivered", Duration::from_secs(15), || {
        c.runtime.message_count(&session) >= 2
    })?;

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

    let refused = c
        .env
        .instrukt(&here)
        .env("T3CODE_THREAD_ID", &native)
        .args(["company", "reply", "--text", "-"])
        .write_stdin("Must be refused after withdrawal.")
        .assert()
        .failure();
    let refused_stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    assert!(
        refused_stderr.contains("has no configured route"),
        "expected route-withdrawal refusal on company reply, got: {refused_stderr}"
    );
    assert_eq!(
        c.teams.posts().len(),
        1,
        "no reply may be posted after route withdrawal"
    );

    for entry in std::fs::read_dir(c.env.log_dir())? {
        let content = std::fs::read_to_string(entry?.path())?;
        assert!(!content.contains(rotated_secret));
        assert!(!content.contains("synthetic-teams-bot-secret"));
    }
    Ok(())
}
