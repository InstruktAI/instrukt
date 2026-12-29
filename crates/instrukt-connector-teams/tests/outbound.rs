//! Integration tests for outbound Teams replies, personal Markdown with
//! channelData metadata, shared-space Adaptive Card TextBlock provenance
//! round-tripping, strict channel thread replies, lost-ack single-attempt
//! handling, private direct messages, and typing-only status.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[path = "support/microsoft.rs"]
mod microsoft;
#[path = "support/secrets.rs"]
mod secrets;

use instrukt_connector::{
    CallMode, Connector, ContextDecision, ContextSelector, Declared, DirectMessageError,
    EarlierFact, Kind, OriginEvidence, PostOrigin, REPLY_REFERENCE_VERSION, ReplyReferenceEnvelope,
    RequestContext, VoiceTranscript, canonical_registration,
};
use instrukt_connector_teams::{
    API_URL_SETTING, TEAMS, TeamsDestination, TeamsEndpoint, TeamsKind, TeamsTarget,
    decode_post_origin_id,
};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use microsoft::MockMicrosoftServer;
use secrets::MapSecrets;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TENANT_ID: &str = "11111111-1111-4111-8111-111111111111";
const APP_ID: &str = "22222222-2222-4222-8222-222222222222";
const TEAM_AAD_ID: &str = "44444444-4444-4444-8444-444444444444";
const USER_ADA: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const USER_BRAM: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

fn outbound_secrets() -> MapSecrets {
    MapSecrets::from_pairs([("${TEAMS_APP_SECRET}", "outbound-secret")])
}

#[derive(Clone, Debug)]
struct RecordedPost {
    url: String,
    body: Value,
}

struct CaptureSelector {
    seen: Vec<(Option<String>, bool, OriginEvidence)>,
}

impl ContextSelector for CaptureSelector {
    fn set_limit(&mut self, _limit: usize) {}
    fn consider(&mut self, fact: &EarlierFact<'_>) -> ContextDecision {
        self.seen
            .push((fact.id.map(str::to_owned), fact.own, fact.origin.clone()));
        ContextDecision::Take
    }
}

fn teams_reg() -> String {
    let mut map = BTreeMap::new();
    map.insert("app_id".to_owned(), APP_ID.to_owned());
    map.insert("tenant_id".to_owned(), TENANT_ID.to_owned());
    canonical_registration(TEAMS, &map)
}

fn make_reply_ref(
    reg: &str,
    conversation: &str,
    now: Timestamp,
    dest: &TeamsDestination,
) -> Result<String, Box<dyn std::error::Error>> {
    let env = ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: reg.to_owned(),
        conversation: conversation.to_owned(),
        activity_at: now,
        destination: serde_json::to_string(dest)?,
    };
    Ok(serde_json::to_string(&env)?)
}

fn sample_origin() -> PostOrigin {
    PostOrigin {
        version: 1,
        nonce: "0123456789abcdef0123456789abcdef".to_owned(),
        digest: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
        answer_to: None,
    }
}

fn personal_destination() -> TeamsDestination {
    TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        target: TeamsTarget::Personal {
            chat_id: "a:personal-ada".to_owned(),
        },
        reply_to_activity_id: "act-p-1".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        sender_name: Some("Ada Lovelace".to_owned()),
        tenant_id: TENANT_ID.to_owned(),
    }
}

fn group_destination() -> TeamsDestination {
    TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        target: TeamsTarget::GroupChat {
            chat_id: "19:group@thread.v2".to_owned(),
        },
        reply_to_activity_id: "g-followup".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        sender_name: Some("Ada Lovelace".to_owned()),
        tenant_id: TENANT_ID.to_owned(),
    }
}

fn channel_destination() -> TeamsDestination {
    TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        target: TeamsTarget::Channel {
            team_id: "19:team@thread.tacv2".to_owned(),
            team_aad_group_id: Some(TEAM_AAD_ID.to_owned()),
            channel_id: "19:chan@thread.tacv2".to_owned(),
            thread_root_id: "17000001".to_owned(),
        },
        reply_to_activity_id: "17000005".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        sender_name: Some("Ada Lovelace".to_owned()),
        tenant_id: TENANT_ID.to_owned(),
    }
}

struct OutboundHarness {
    posts: Arc<Mutex<Vec<RecordedPost>>>,
    fail_channel_send: Arc<AtomicBool>,
    drop_connection_on_send: Arc<AtomicBool>,
    send_hits: Arc<AtomicUsize>,
    server: MockMicrosoftServer,
}

impl OutboundHarness {
    fn start() -> Result<Self, Box<dyn std::error::Error>> {
        let posts = Arc::new(Mutex::new(Vec::<RecordedPost>::new()));
        let fail_channel_send = Arc::new(AtomicBool::new(false));
        let drop_connection_on_send = Arc::new(AtomicBool::new(false));
        let send_hits = Arc::new(AtomicUsize::new(0));
        let posted_card_for_roundtrip = Arc::new(Mutex::new(Option::<Value>::None));

        let bg_posts = Arc::clone(&posts);
        let bg_fail = Arc::clone(&fail_channel_send);
        let bg_drop = Arc::clone(&drop_connection_on_send);
        let bg_send_hits = Arc::clone(&send_hits);
        let bg_card = Arc::clone(&posted_card_for_roundtrip);

        let (server, _hits) = MockMicrosoftServer::start(Arc::new(
            move |host, url, _headers, body| {
                let body_str = String::from_utf8_lossy(body);
                let json_hdr = vec![("Content-Type".into(), "application/json".into())];

                if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token") {
                    return Some((
                    200,
                    json_hdr,
                    json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok-out"})
                        .to_string()
                        .into_bytes(),
                ));
                }

                if host == "smba.trafficmanager.net" && url.starts_with("/emea/v3/conversations/") {
                    bg_send_hits.fetch_add(1, Ordering::SeqCst);
                    if bg_drop.load(Ordering::SeqCst) {
                        return None;
                    }
                    let parsed: Value = serde_json::from_str(&body_str).unwrap_or(Value::Null);
                    if let Ok(mut list) = bg_posts.lock() {
                        list.push(RecordedPost {
                            url: url.to_owned(),
                            body: parsed.clone(),
                        });
                    }
                    if bg_fail.load(Ordering::SeqCst) && url.contains("19%3Achan%40thread.tacv2") {
                        return Some((
                            500,
                            json_hdr,
                            json!({"error": "thread unavailable"})
                                .to_string()
                                .into_bytes(),
                        ));
                    }
                    if let Some(card_content) = parsed
                        .get("attachments")
                        .and_then(|a| a.get(0))
                        .and_then(|a| a.get("content"))
                        && let Ok(mut slot) = bg_card.lock()
                    {
                        *slot = Some(card_content.clone());
                    }
                    return Some((
                        201,
                        json_hdr,
                        json!({"id": format!("post-{}", bg_send_hits.load(Ordering::SeqCst))})
                            .to_string()
                            .into_bytes(),
                    ));
                }

                if host == "graph.microsoft.com"
                    && url.starts_with("/v1.0/chats/19%3Agroup%40thread.v2/messages")
                {
                    let card_json = bg_card
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .unwrap_or(Value::Null);
                    return Some((
                    200,
                    json_hdr,
                    json!({
                        "value": [
                            {
                                "id": "g-followup",
                                "chatId": "19:group@thread.v2",
                                "messageType": "message",
                                "createdDateTime": "2026-12-10T10:02:00Z",
                                "from": {"user": {"id": USER_ADA, "displayName": "Ada"}},
                                "body": {"contentType": "html", "content": "<p><at id=\"0\">Office</at> thanks</p>"},
                                "mentions": [{
                                    "id": 0,
                                    "mentionText": "Office",
                                    "mentioned": {"application": {"id": APP_ID, "applicationIdentityType": "bot"}}
                                }],
                                "attachments": []
                            },
                            {
                                "id": "g-bot-reply",
                                "chatId": "19:group@thread.v2",
                                "messageType": "message",
                                "createdDateTime": "2026-12-10T10:01:00Z",
                                "from": {"application": {"id": APP_ID, "displayName": "Office", "applicationIdentityType": "bot"}},
                                "body": {"contentType": "html", "content": "<attachment id=\"card-0\"></attachment>"},
                                "mentions": [],
                                "attachments": [{
                                    "id": "card-0",
                                    "contentType": "application/vnd.microsoft.card.adaptive",
                                    "content": serde_json::to_string(&card_json).unwrap_or_default()
                                }]
                            }
                        ]
                    })
                    .to_string()
                    .into_bytes(),
                ));
                }

                Some((404, vec![], b"{}".to_vec()))
            },
        ))?;

        Ok(Self {
            posts,
            fail_channel_send,
            drop_connection_on_send,
            send_hits,
            server,
        })
    }

    fn connector(&self, now: Timestamp) -> Result<Box<dyn Connector>, Box<dyn std::error::Error>> {
        let gate = Gate::new(
            Arc::new(move || now),
            Arc::new(std::time::Instant::now),
            Report::to(|_| {}),
        );
        let base_url = self.server.base_url.clone();
        let lookup = move |k: &str| (k == API_URL_SETTING).then(|| base_url.clone());
        let endpoint = TeamsEndpoint::from_lookup_metered(
            &lookup,
            gate,
            CallMeter::new(),
            "company.reply",
            CallMode::OneShot,
        )?;
        let kind = TeamsKind::new(endpoint);
        let mut declared = Declared::default();
        declared.insert_text("tenant_id", TENANT_ID);
        declared.insert_text("app_id", APP_ID);
        declared.insert_text("app_secret", "${TEAMS_APP_SECRET}");
        Ok(kind.open("acme", "teams", &declared, &outbound_secrets())?)
    }
}

#[tokio::test]
async fn missing_reply_reference_fails_before_provider_request() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let origin = sample_origin();

    let err = conn
        .answer(
            "a:personal-ada",
            "hello",
            Some(&origin),
            RequestContext::default(),
        )
        .await;
    assert!(err.is_err());
    assert_eq!(harness.send_hits.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn personal_answer_posts_markdown_with_channel_data_origin() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let origin = sample_origin();

    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_destination())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));
    let md = "Summary:\n```rust\nfn ok() {}\n```\n| a | b |\n|---|---|\n| 1 | 2 |";
    let receipt = conn
        .answer("a:personal-ada", md, Some(&origin), personal_ctx)
        .await?;
    assert!(receipt.message_id.is_some());

    let recorded = harness
        .posts
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?;
    let last = recorded.last().ok_or("missing personal post")?;
    assert_eq!(
        last.url,
        "/emea/v3/conversations/a%3Apersonal-ada/activities"
    );
    assert_eq!(last.body["textFormat"], "markdown");
    assert_eq!(last.body["text"], md);
    let encoded_origin = last.body["channelData"]["instruktOrigin"]
        .as_str()
        .ok_or("missing channelData.instruktOrigin")?;
    assert_eq!(
        decode_post_origin_id(encoded_origin),
        Some(OriginEvidence::Present(origin))
    );
    Ok(())
}

#[tokio::test]
async fn group_chat_adaptive_card_round_trips_origin_into_capture() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let origin = PostOrigin {
        answer_to: Some("t3:asking".to_owned()),
        ..sample_origin()
    };

    let group_ref = make_reply_ref(&reg, "19:group@thread.v2", now, &group_destination())?;
    let group_ctx = RequestContext::new(Some(&reg), Some(&group_ref));
    conn.answer(
        "19:group@thread.v2",
        "Shared answer text",
        Some(&origin),
        group_ctx,
    )
    .await?;

    let mut selector = CaptureSelector { seen: Vec::new() };
    let captured = conn
        .capture(
            "19:group@thread.v2",
            "g-followup",
            "thanks",
            group_ctx,
            &mut selector,
        )
        .await?;
    assert_eq!(selector.seen.len(), 1);
    assert_eq!(selector.seen[0].0.as_deref(), Some("g-bot-reply"));
    assert!(selector.seen[0].1);
    assert_eq!(selector.seen[0].2, OriginEvidence::Present(origin));
    assert_eq!(captured.selected_newest_first[0].text, "Shared answer text");
    Ok(())
}

#[tokio::test]
async fn channel_reply_targets_thread_root_and_never_retries_top_level() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let origin = sample_origin();

    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_destination())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));

    conn.answer(chan_conv, "Thread reply", Some(&origin), chan_ctx)
        .await?;
    {
        let recorded = harness
            .posts
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?;
        let last = recorded.last().ok_or("missing channel post")?;
        assert_eq!(
            last.url,
            "/emea/v3/conversations/19%3Achan%40thread.tacv2%3Bmessageid%3D17000001/activities/17000001"
        );
    }

    let before_fail = harness.send_hits.load(Ordering::SeqCst);
    harness.fail_channel_send.store(true, Ordering::SeqCst);
    assert!(
        conn.answer(chan_conv, "Will fail", Some(&origin), chan_ctx)
            .await
            .is_err()
    );
    assert_eq!(harness.send_hits.load(Ordering::SeqCst), before_fail + 1);
    Ok(())
}

#[tokio::test]
async fn lost_acknowledgement_makes_single_attempt_and_returns_error() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let origin = sample_origin();

    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_destination())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));
    harness
        .drop_connection_on_send
        .store(true, Ordering::SeqCst);
    assert!(
        conn.answer("a:personal-ada", "Uncertain", Some(&origin), personal_ctx)
            .await
            .is_err()
    );
    assert_eq!(harness.send_hits.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn declared_character_limit_fits_posted_adaptive_card_with_worst_case_json_escaping()
-> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let origin = sample_origin();

    let group_ref = make_reply_ref(&reg, "19:group@thread.v2", now, &group_destination())?;
    let group_ctx = RequestContext::new(Some(&reg), Some(&group_ref));
    // Worst-case JSON escaping expands every character to 6 bytes (`\u0001`).
    let worst_text = "\u{0001}".repeat(instrukt_connector_teams::TEAMS_MESSAGE_LIMIT);
    conn.answer("19:group@thread.v2", &worst_text, Some(&origin), group_ctx)
        .await?;

    let recorded = harness
        .posts
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?;
    let last = recorded.last().ok_or("missing posted card")?;
    let encoded = serde_json::to_vec(&last.body)?;
    assert!(
        encoded.len() < 24 * 1024,
        "worst-case posted Adaptive Card ({} bytes) must stay well below 28 KB",
        encoded.len()
    );
    Ok(())
}

#[tokio::test]
async fn direct_message_refuses_wrong_recipient_without_posting() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_destination())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    assert!(matches!(
        conn.direct_message(USER_BRAM, "sign in", personal_ctx)
            .await,
        Err(DirectMessageError::Final(_))
    ));
    assert_eq!(harness.send_hits.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn direct_message_refuses_shared_space_context_without_posting() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let group_ref = make_reply_ref(&reg, "19:group@thread.v2", now, &group_destination())?;
    let group_ctx = RequestContext::new(Some(&reg), Some(&group_ref));

    assert!(matches!(
        conn.direct_message(USER_ADA, "sign in", group_ctx).await,
        Err(DirectMessageError::Final(_))
    ));
    assert_eq!(harness.send_hits.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn direct_message_sends_to_matching_personal_recipient() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_destination())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    let dm_ok = conn
        .direct_message(USER_ADA, "Private sign-in link", personal_ctx)
        .await?;
    assert_eq!(dm_ok.channel.as_deref(), Some("a:personal-ada"));
    Ok(())
}

#[tokio::test]
async fn status_with_text_emits_typing_activity() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_destination())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    let place = conn.place("a:personal-ada", "act-p-1");
    conn.status(&place, Some("Working..."), personal_ctx)
        .await?;
    let recorded = harness
        .posts
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?;
    let last = recorded.last().ok_or("missing typing")?;
    assert_eq!(last.body["type"], "typing");
    Ok(())
}

#[tokio::test]
async fn status_clear_emits_no_activity() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_destination())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    let place = conn.place("a:personal-ada", "act-p-1");
    conn.status(&place, None, personal_ctx).await?;
    assert_eq!(harness.send_hits.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn turn_away_posts_refusal_to_target_channel_thread() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_destination())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));

    conn.turn_away(chan_conv, "Refused", chan_ctx).await?;
    let recorded = harness
        .posts
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?;
    let last = recorded.last().ok_or("missing turn_away post")?;
    assert_eq!(
        last.url,
        "/emea/v3/conversations/19%3Achan%40thread.tacv2%3Bmessageid%3D17000001/activities/17000001"
    );
    assert_eq!(
        last.body["attachments"][0]["content"]["body"][0]["text"],
        "Refused"
    );
    Ok(())
}

#[tokio::test]
async fn unavailable_notice_mentions_waiting_member_without_fabricating_for_others() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_destination())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));

    conn.unavailable_notice(chan_conv, USER_ADA, "Temporarily unavailable", chan_ctx)
        .await?;
    {
        let recorded = harness
            .posts
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?;
        let last = recorded.last().ok_or("missing unavailable_notice post")?;
        assert_eq!(
            last.url,
            "/emea/v3/conversations/19%3Achan%40thread.tacv2%3Bmessageid%3D17000001/activities/17000001"
        );
        let card = &last.body["attachments"][0]["content"];
        assert_eq!(
            card["body"][0]["text"],
            "<at>Ada Lovelace</at> Temporarily unavailable"
        );
        assert_eq!(
            card["msteams"]["entities"],
            json!([{
                "type": "mention",
                "text": "<at>Ada Lovelace</at>",
                "mentioned": {
                    "id": USER_ADA,
                    "name": "Ada Lovelace",
                }
            }])
        );
    }

    // Waiting member differs from `dest.sender_aad_id` and Graph cannot resolve
    // them: post the notice cleanly without fabricating a mention for Ada.
    conn.unavailable_notice(chan_conv, USER_BRAM, "Temporarily unavailable", chan_ctx)
        .await?;
    {
        let recorded = harness
            .posts
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?;
        let last = recorded.last().ok_or("missing second notice post")?;
        let card = &last.body["attachments"][0]["content"];
        assert_eq!(card["body"][0]["text"], "Temporarily unavailable");
        assert!(card.get("msteams").is_none());
    }
    Ok(())
}

#[tokio::test]
async fn voice_transcript_echo_posts_rich_text_card_across_scopes_and_excludes_from_capture()
-> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let harness = OutboundHarness::start()?;
    let conn = harness.connector(now)?;
    assert!(conn.supports_voice_transcript());

    // 1. Personal chat with special characters in display name and multi-line + multi-clip transcripts.
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_destination())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));
    conn.post_voice_transcript(
        "a:personal-ada",
        VoiceTranscript {
            speaker: Some("Ann*a_B"),
            transcripts: &["First *line*\nSecond _line_", "Second clip."],
        },
        personal_ctx,
    )
    .await?;
    {
        let recorded = harness
            .posts
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?;
        let last = recorded.last().ok_or("missing personal echo")?;
        assert_eq!(
            last.url,
            "/emea/v3/conversations/a%3Apersonal-ada/activities"
        );
        let card = &last.body["attachments"][0]["content"];
        assert_eq!(card["type"], "AdaptiveCard");
        let body = card["body"].as_array().ok_or("missing card body")?;
        assert_eq!(body.len(), 3);
        assert_eq!(body[0]["type"], "RichTextBlock");
        assert_eq!(body[0]["id"], "instrukt:voice-transcript:v1");
        assert_eq!(body[0]["inlines"][0]["text"], "Ann*a_B");
        assert_eq!(body[0]["inlines"][0]["weight"], "bolder");
        assert_eq!(body[0]["inlines"][1]["text"], " said:");
        assert_eq!(body[0]["inlines"][1]["weight"], "default");
        assert_eq!(body[1]["type"], "Container");
        assert_eq!(body[1]["style"], "emphasis");
        assert_eq!(
            body[1]["items"][0]["inlines"][1]["text"],
            "First *line*\nSecond _line_"
        );
        assert_eq!(body[2]["items"][0]["inlines"][1]["text"], "Second clip.");
    }

    // 2. Unnamed speaker in channel thread targets the verified thread root and omits the name line.
    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_destination())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));
    conn.post_voice_transcript(
        chan_conv,
        VoiceTranscript {
            speaker: None,
            transcripts: &["Unnamed clip."],
        },
        chan_ctx,
    )
    .await?;
    {
        let recorded = harness
            .posts
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?;
        let last = recorded.last().ok_or("missing channel echo")?;
        assert_eq!(
            last.url,
            "/emea/v3/conversations/19%3Achan%40thread.tacv2%3Bmessageid%3D17000001/activities/17000001"
        );
        let body = last.body["attachments"][0]["content"]["body"]
            .as_array()
            .ok_or("missing channel card body")?;
        assert_eq!(body.len(), 1);
        assert_eq!(body[0]["type"], "Container");
        assert_eq!(body[0]["id"], "instrukt:voice-transcript:v1");
        assert_eq!(body[0]["items"][0]["inlines"][1]["text"], "Unnamed clip.");
    }

    // 3. Group chat echo round-trips through Microsoft Graph and is excluded from context capture.
    let group_ref = make_reply_ref(&reg, "19:group@thread.v2", now, &group_destination())?;
    let group_ctx = RequestContext::new(Some(&reg), Some(&group_ref));
    conn.post_voice_transcript(
        "19:group@thread.v2",
        VoiceTranscript {
            speaker: Some("Ada Lovelace"),
            transcripts: &["Spoken in group chat."],
        },
        group_ctx,
    )
    .await?;

    let mut selector = CaptureSelector { seen: Vec::new() };
    let captured = conn
        .capture(
            "19:group@thread.v2",
            "g-followup",
            "thanks",
            group_ctx,
            &mut selector,
        )
        .await?;
    assert!(
        selector.seen.is_empty(),
        "own-bot voice transcript card must be excluded before ContextSelector: {:?}",
        selector.seen
    );
    assert!(captured.selected_newest_first.is_empty());

    // 4. Long transcript splits across multiple cards within TEAMS_MESSAGE_LIMIT and 24 KiB JSON ceiling.
    let posts_before = harness
        .posts
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?
        .len();
    let long_clip = "word ".repeat(1_000); // 5,000 chars > TEAMS_MESSAGE_LIMIT (3,500)
    conn.post_voice_transcript(
        "a:personal-ada",
        VoiceTranscript {
            speaker: Some("Ada"),
            transcripts: &[&long_clip],
        },
        personal_ctx,
    )
    .await?;
    let recorded = harness
        .posts
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?;
    let split_posts = &recorded[posts_before..];
    assert!(split_posts.len() >= 2);
    let mut reassembled = String::new();
    for post in split_posts {
        let encoded = serde_json::to_vec(&post.body)?;
        assert!(
            encoded.len() <= 24 * 1024,
            "voice echo card exceeded 24 KiB ceiling: {} bytes",
            encoded.len()
        );
        let clip_text = post.body["attachments"][0]["content"]["body"][1]["items"][0]["inlines"][1]
            ["text"]
            .as_str()
            .ok_or("missing split clip text")?;
        reassembled.push_str(clip_text);
    }
    assert_eq!(reassembled, long_clip);
    Ok(())
}
