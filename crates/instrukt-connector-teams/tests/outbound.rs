//! T9 integration tests: verified outbound Teams replies, personal Markdown
//! with channelData metadata, shared-space Adaptive Card TextBlock provenance
//! round-tripping with T7 capture, strict channel thread replies (never
//! retrying top-level), lost acknowledgement single-attempt handling, private
//! direct messages (recipient & personal-only checks), typing-only status, and
//! unsupported discovery/outreach refusal.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use instrukt_connector::{
    Connector, ConnectorError, ContextDecision, ContextSelector, Declared, DirectMessageError,
    EarlierFact, Kind, OriginEvidence, PostOrigin, REPLY_REFERENCE_VERSION, ReplyReferenceEnvelope,
    RequestContext, SecretResolver, TargetSpec,
};
use instrukt_connector_teams::{
    API_URL_SETTING, CallMode, LOOPBACK_TARGET_HOST_HEADER, TeamsConversationKind,
    TeamsDestination, TeamsEndpoint, TeamsKind, canonical_teams_registration,
};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use serde_json::{Value, json};

const TENANT_ID: &str = "11111111-1111-4111-8111-111111111111";
const APP_ID: &str = "22222222-2222-4222-8222-222222222222";
const TEAM_AAD_ID: &str = "44444444-4444-4444-8444-444444444444";
const USER_ADA: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const USER_BRAM: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

struct StaticSecrets;

impl SecretResolver for StaticSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        if reference == "${TEAMS_APP_SECRET}" {
            Ok("outbound-secret".to_owned())
        } else {
            Err(ConnectorError::new("unknown secret"))
        }
    }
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

fn make_connector(
    base_url: &str,
    now: Timestamp,
) -> Result<Box<dyn Connector>, Box<dyn std::error::Error>> {
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        Report::to(|_| {}),
    );
    let lookup = |k: &str| (k == API_URL_SETTING).then(|| base_url.to_owned());
    let endpoint =
        TeamsEndpoint::from_lookup_metered(&lookup, gate, CallMeter::new(), "company.reply")?
            .with_mode(CallMode::OneShot);
    let kind = TeamsKind::new(endpoint);
    let mut declared = Declared::default();
    declared.insert_text("tenant_id", TENANT_ID);
    declared.insert_text("app_id", APP_ID);
    declared.insert_text("app_secret", "${TEAMS_APP_SECRET}");
    Ok(kind.open("acme", "teams", &declared, &StaticSecrets)?)
}

#[tokio::test]
async fn outbound_posts_preserve_audience_provenance_round_trip_and_fail_closed()
-> Result<(), Box<dyn std::error::Error>> {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = canonical_teams_registration(TENANT_ID, APP_ID);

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

    let server = Arc::new(
        tiny_http::Server::http("127.0.0.1:0").map_err(|e| std::io::Error::other(e.to_string()))?,
    );
    let base_url = format!("http://{}", server.server_addr());
    let bg_server = Arc::clone(&server);

    let handle = std::thread::spawn(move || {
        for mut req in bg_server.incoming_requests() {
            let host = req
                .headers()
                .iter()
                .find(|h| h.field.equiv(LOOPBACK_TARGET_HOST_HEADER))
                .map(|h| h.value.as_str().to_owned())
                .unwrap_or_default();
            let url = req.url().to_owned();
            let mut body_str = String::new();
            let _ = req.as_reader().read_to_string(&mut body_str);

            if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token") {
                let mut resp = tiny_http::Response::from_string(
                    json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok-out"})
                        .to_string(),
                )
                .with_status_code(200);
                if let Ok(h) = tiny_http::Header::from_bytes("Content-Type", "application/json") {
                    resp = resp.with_header(h);
                }
                let _ = req.respond(resp);
                continue;
            }

            if host == "smba.trafficmanager.net" && url.starts_with("/emea/v3/conversations/") {
                bg_send_hits.fetch_add(1, Ordering::SeqCst);
                if bg_drop.load(Ordering::SeqCst) {
                    // Drop the request without replying to simulate a lost ack.
                    drop(req);
                    continue;
                }
                let parsed: Value = serde_json::from_str(&body_str).unwrap_or(Value::Null);
                if let Ok(mut list) = bg_posts.lock() {
                    list.push(RecordedPost {
                        url: url.clone(),
                        body: parsed.clone(),
                    });
                }
                if bg_fail.load(Ordering::SeqCst) && url.contains("19%3Achan%40thread.tacv2") {
                    let resp = tiny_http::Response::from_string(
                        json!({"error": "thread unavailable"}).to_string(),
                    )
                    .with_status_code(500);
                    let _ = req.respond(resp);
                    continue;
                }
                if let Some(card_content) = parsed
                    .get("attachments")
                    .and_then(|a| a.get(0))
                    .and_then(|a| a.get("content"))
                    && let Ok(mut slot) = bg_card.lock()
                {
                    *slot = Some(card_content.clone());
                }
                let resp = tiny_http::Response::from_string(
                    json!({"id": format!("post-{}", bg_send_hits.load(Ordering::SeqCst))})
                        .to_string(),
                )
                .with_status_code(201);
                let _ = req.respond(resp);
                continue;
            }

            // Graph group chat messages endpoint for T7 round-trip provenance proof.
            if host == "graph.microsoft.com"
                && url.starts_with("/v1.0/chats/19%3Agroup%40thread.v2/messages")
            {
                let card_json = bg_card
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .unwrap_or(Value::Null);
                let resp = tiny_http::Response::from_string(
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
                    .to_string(),
                )
                .with_status_code(200);
                let _ = req.respond(resp);
                continue;
            }

            let _ = req.respond(tiny_http::Response::from_string("{}").with_status_code(404));
        }
    });

    let conn = make_connector(&base_url, now)?;
    let origin = PostOrigin {
        version: 1,
        nonce: "0123456789abcdef0123456789abcdef".to_owned(),
        digest: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
    };

    // 1. Missing or stale reference fails before ANY provider request.
    let missing_err = conn
        .answer(
            "a:personal-ada",
            "hello",
            Some(&origin),
            RequestContext::default(),
        )
        .await;
    assert!(missing_err.is_err());
    assert_eq!(send_hits.load(Ordering::SeqCst), 0);

    // 2. Personal reply uses native extended Markdown + opaque channelData (no visible marker).
    let personal_dest = TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        kind: TeamsConversationKind::Personal,
        conversation_id: "a:personal-ada".to_owned(),
        channel_id: None,
        team_id: None,
        team_aad_group_id: None,
        thread_root_id: None,
        reply_to_activity_id: "act-p-1".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        tenant_id: TENANT_ID.to_owned(),
    };
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest)?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));
    let md = "Summary:\n```rust\nfn ok() {}\n```\n| a | b |\n|---|---|\n| 1 | 2 |";
    let receipt = conn
        .answer("a:personal-ada", md, Some(&origin), personal_ctx)
        .await?;
    assert!(receipt.message_id.is_some());
    {
        let recorded = posts.lock().map_err(|_| std::io::Error::other("lock"))?;
        let last = recorded.last().ok_or("missing personal post")?;
        assert_eq!(
            last.url,
            "/emea/v3/conversations/a%3Apersonal-ada/activities"
        );
        assert_eq!(last.body["textFormat"], "markdown");
        assert_eq!(last.body["text"], md);
        assert!(
            !md.contains("instrukt:origin:"),
            "visible text must never carry marker"
        );
        assert!(
            last.body["channelData"]["instruktOrigin"]
                .as_str()
                .is_some_and(|s| s.starts_with("instrukt:origin:v1:"))
        );
    }

    // 3. Group chat reply wraps verbatim text in Adaptive Card TextBlock with
    //    opaque PostOrigin in non-visible `id`, and T7 capture round-trips it!
    let group_dest = TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        kind: TeamsConversationKind::GroupChat,
        conversation_id: "19:group@thread.v2".to_owned(),
        channel_id: None,
        team_id: None,
        team_aad_group_id: None,
        thread_root_id: None,
        reply_to_activity_id: "g-followup".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        tenant_id: TENANT_ID.to_owned(),
    };
    let group_ref = make_reply_ref(&reg, "19:group@thread.v2", now, &group_dest)?;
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
    assert!(selector.seen[0].1, "own bot post must be detected");
    assert_eq!(
        selector.seen[0].2,
        OriginEvidence::Present(origin.clone()),
        "shared Adaptive Card TextBlock.id must round-trip exact PostOrigin into T7"
    );
    assert_eq!(captured.selected_newest_first[0].text, "Shared answer text");

    // 4. Channel reply targets strictly the verified thread root, and failed
    //    thread send makes exactly ONE attempt (never retries top-level).
    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_dest = TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        kind: TeamsConversationKind::Channel,
        conversation_id: chan_conv.to_owned(),
        channel_id: Some("19:chan@thread.tacv2".to_owned()),
        team_id: Some("19:team@thread.tacv2".to_owned()),
        team_aad_group_id: Some(TEAM_AAD_ID.to_owned()),
        thread_root_id: Some("17000001".to_owned()),
        reply_to_activity_id: "17000005".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        tenant_id: TENANT_ID.to_owned(),
    };
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &chan_dest)?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));

    conn.answer(chan_conv, "Thread reply", Some(&origin), chan_ctx)
        .await?;
    {
        let recorded = posts.lock().map_err(|_| std::io::Error::other("lock"))?;
        let last = recorded.last().ok_or("missing channel post")?;
        assert_eq!(
            last.url,
            "/emea/v3/conversations/19%3Achan%40thread.tacv2%3Bmessageid%3D17000001/activities/17000001"
        );
    }

    let before_fail = send_hits.load(Ordering::SeqCst);
    fail_channel_send.store(true, Ordering::SeqCst);
    let fail_res = conn
        .answer(chan_conv, "Will fail", Some(&origin), chan_ctx)
        .await;
    assert!(fail_res.is_err());
    assert_eq!(
        send_hits.load(Ordering::SeqCst),
        before_fail + 1,
        "failed channel thread send must make exactly 1 attempt and never fall back to top-level"
    );
    fail_channel_send.store(false, Ordering::SeqCst);

    // 5. Lost acknowledgement makes exactly 1 attempt and surfaces AnswerError.
    let before_drop = send_hits.load(Ordering::SeqCst);
    drop_connection_on_send.store(true, Ordering::SeqCst);
    let lost_res = conn
        .answer("a:personal-ada", "Uncertain", Some(&origin), personal_ctx)
        .await;
    assert!(lost_res.is_err());
    assert_eq!(
        send_hits.load(Ordering::SeqCst),
        before_drop + 1,
        "lost acknowledgement must not retry"
    );
    drop_connection_on_send.store(false, Ordering::SeqCst);

    // 6. direct_message: refuses wrong recipient & shared conversation with ZERO sends;
    //    succeeds ONLY for verified personal destination of exact recipient.
    let before_dm = send_hits.load(Ordering::SeqCst);
    assert!(matches!(
        conn.direct_message(USER_BRAM, "sign in", personal_ctx)
            .await,
        Err(DirectMessageError::Final(_))
    ));
    assert!(matches!(
        conn.direct_message(USER_ADA, "sign in", group_ctx).await,
        Err(DirectMessageError::Final(_))
    ));
    assert_eq!(
        send_hits.load(Ordering::SeqCst),
        before_dm,
        "wrong recipient and shared destination must fail before any provider call"
    );
    let dm_ok = conn
        .direct_message(USER_ADA, "Private sign-in link", personal_ctx)
        .await?;
    assert_eq!(dm_ok.channel.as_deref(), Some("a:personal-ada"));

    // 7. status: Some emits typing indicator (never persistent message), None is a zero-call no-op.
    let place = conn.place("a:personal-ada", "act-p-1");
    conn.status(&place, Some("Working..."), personal_ctx)
        .await?;
    {
        let recorded = posts.lock().map_err(|_| std::io::Error::other("lock"))?;
        let last = recorded.last().ok_or("missing typing")?;
        assert_eq!(last.body["type"], "typing");
    }
    let after_typing = send_hits.load(Ordering::SeqCst);
    conn.status(&place, None, personal_ctx).await?;
    assert_eq!(
        send_hits.load(Ordering::SeqCst),
        after_typing,
        "clearing Teams status must not post any message"
    );

    // 8. turn_away and unavailable_notice succeed on verified destinations.
    conn.turn_away(chan_conv, "Refused", chan_ctx).await?;
    conn.unavailable_notice(chan_conv, USER_ADA, "Temporarily unavailable", chan_ctx)
        .await?;

    // 9. Discovery and arbitrary target outreach remain unsupported.
    assert!(conn.list_members().await.is_err());
    assert!(conn.list_channels().await.is_err());
    let spec = TargetSpec::parse("ada@acme.example")?;
    assert!(conn.resolve_target(&spec).await.is_err());

    server.unblock();
    let _ = handle.join();
    Ok(())
}
