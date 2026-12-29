//! Protocol-level integration tests for `instrukt-connector-telegram` against
//! a real local loopback HTTP stand-in for the Telegram Bot API.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use instrukt_connector::{
    Admission, AnswerDisposition, Attachment, AttachmentFetchError, CallMode, Connector,
    ConnectorError, ContextDecision, ContextSelector, Declared, EarlierFact, Inbox, Incoming, Kind,
    MessageAddress, PermissionCheck, RequestContext, SecretResolver, TargetSpec,
};
use instrukt_connector_telegram::{
    API_URL_SETTING, TELEGRAM, TELEGRAM_DECLARATION, TELEGRAM_MESSAGE_LIMIT, TelegramConnector,
    TelegramEndpoint, TelegramKind,
};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use serde_json::{Value, json};
use tiny_http::{Header, Response, Server, StatusCode};
use tokio::sync::watch;

struct MockResponse {
    status: u16,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}

impl MockResponse {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            body: serde_json::to_vec(&value).unwrap_or_default(),
            headers: vec![("Content-Type".into(), "application/json".into())],
        }
    }

    fn bytes(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            body,
            headers: vec![("Content-Type".into(), "application/octet-stream".into())],
        }
    }

    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    path: String,
    body: String,
}

type Responder = Arc<dyn Fn(&RecordedRequest) -> MockResponse + Send + Sync>;

struct FakeTelegramServer {
    base_url: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FakeTelegramServer {
    fn start(responder: Responder) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let server = Server::http("127.0.0.1:0")?;
        let addr = server
            .server_addr()
            .to_ip()
            .ok_or("tiny_http server had no IP address")?;
        let base_url = format!("http://{addr}");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_bg = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match server.recv_timeout(Duration::from_millis(25)) {
                    Ok(Some(mut req)) => {
                        let mut body = String::new();
                        let _ = req.as_reader().read_to_string(&mut body);
                        let recorded = RecordedRequest {
                            path: req.url().to_owned(),
                            body,
                        };
                        requests_bg
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(recorded.clone());
                        let reply = responder(&recorded);
                        let mut response = Response::from_data(reply.body)
                            .with_status_code(StatusCode(reply.status));
                        for (k, v) in reply.headers {
                            if let Ok(hdr) = Header::from_bytes(k.as_bytes(), v.as_bytes()) {
                                response = response.with_header(hdr);
                            }
                        }
                        let _ = req.respond(response);
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            base_url,
            requests,
            stop,
            handle: Some(handle),
        })
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for FakeTelegramServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct MapSecrets(std::collections::HashMap<String, String>);

impl SecretResolver for MapSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        self.0
            .get(reference)
            .cloned()
            .ok_or_else(|| ConnectorError::new("missing secret"))
    }
}

struct RecordingInbox {
    retained: Mutex<Vec<Incoming>>,
    fail_on_message: Mutex<Option<String>>,
    connected_count: AtomicUsize,
    unretained_causes: Mutex<Vec<String>>,
    notify: tokio::sync::Notify,
}

impl RecordingInbox {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            retained: Mutex::new(Vec::new()),
            fail_on_message: Mutex::new(None),
            connected_count: AtomicUsize::new(0),
            unretained_causes: Mutex::new(Vec::new()),
            notify: tokio::sync::Notify::new(),
        })
    }

    fn set_fail_on(&self, message: Option<&str>) {
        *self
            .fail_on_message
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = message.map(str::to_owned);
    }

    fn retained(&self) -> Vec<Incoming> {
        self.retained
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Inbox for RecordingInbox {
    fn retain(&self, incoming: Incoming) -> Result<(), ConnectorError> {
        if self
            .fail_on_message
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_deref()
            == Some(incoming.message.as_str())
        {
            return Err(ConnectorError::new("simulated JetStream retain outage"));
        }
        self.retained
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(incoming);
        self.notify.notify_waiters();
        Ok(())
    }

    fn member_joined(&self, _member: &str) -> Result<(), ConnectorError> {
        Ok(())
    }

    fn connected(&self) {
        self.connected_count.fetch_add(1, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    fn unretained(&self, cause: &str) {
        self.unretained_causes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(cause.to_owned());
        self.notify.notify_waiters();
    }
}

struct NoopSelector {
    limit: Option<usize>,
}

impl ContextSelector for NoopSelector {
    fn set_limit(&mut self, limit: usize) {
        self.limit = Some(limit);
    }

    fn consider(&mut self, _fact: &EarlierFact<'_>) -> ContextDecision {
        ContextDecision::Stop
    }
}

fn make_gate() -> Gate {
    Gate::new(
        Arc::new(Timestamp::now),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    )
}

fn make_endpoint(
    base_url: &str,
    gate: Gate,
    meter: CallMeter,
    mode: CallMode,
) -> Result<TelegramEndpoint, instrukt_connector_telegram::TelegramError> {
    let url = base_url.to_owned();
    let lookup = move |k: &str| (k == API_URL_SETTING).then(|| url.clone());
    TelegramEndpoint::from_lookup_metered(&lookup, gate, meter, "connector.telegram", mode)
}

#[tokio::test]
async fn check_permissions_verifies_get_me_and_redacts_token_on_failures() {
    let secret_token = "123456:SUPER_SECRET_BOT_TOKEN_XYZ";
    let server = FakeTelegramServer::start(Arc::new(|req| {
        if req.path.ends_with("/getMe") && req.path.contains("GOOD_TOKEN") {
            MockResponse::json(
                200,
                json!({"ok": true, "result": {"id": 999, "is_bot": true, "first_name": "Support", "username": "acme_support_bot"}}),
            )
        } else if req.path.ends_with("/getMe") && req.path.contains("SUPER_SECRET_BOT_TOKEN_XYZ") {
            MockResponse::json(
                401,
                json!({"ok": false, "error_code": 401, "description": "Unauthorized: bad token 123456:SUPER_SECRET_BOT_TOKEN_XYZ"}),
            )
        } else {
            MockResponse::json(
                404,
                json!({"ok": false, "error_code": 404, "description": "Not Found"}),
            )
        }
    }))
    .unwrap();

    let gate = make_gate();
    let meter = CallMeter::new();
    let ep = make_endpoint(
        &server.base_url,
        gate.clone(),
        meter.clone(),
        CallMode::LongLived,
    )
    .unwrap();

    let ok_conn =
        TelegramConnector::open_direct("acme", "support", ep.clone(), "100:GOOD_TOKEN").unwrap();
    assert_eq!(
        ok_conn.check_permissions().await.unwrap(),
        PermissionCheck::Ready
    );

    let bad_conn =
        TelegramConnector::open_direct("acme", "broken", ep.clone(), secret_token).unwrap();
    let err = bad_conn.check_permissions().await.unwrap_err();
    let msg = err.to_string();
    assert!(!msg.contains(secret_token), "token leaked in error: {msg}");
    assert!(
        !msg.contains("SUPER_SECRET_BOT_TOKEN_XYZ"),
        "token leaked: {msg}"
    );
    assert!(
        err.wait.is_some(),
        "401 should produce an outside-gate wait"
    );
    assert_eq!(TELEGRAM_DECLARATION.key, TELEGRAM);
    assert_eq!(ok_conn.limits().message_chars, TELEGRAM_MESSAGE_LIMIT);
    assert!(ok_conn.limits().working_refresh.is_some());
}

#[tokio::test]
async fn listen_handles_409_conflict_filtering_and_mid_batch_recovery_without_data_loss() {
    let batch_queue: Arc<Mutex<VecDeque<MockResponse>>> = Arc::new(Mutex::new(VecDeque::from([
        // 1. Initial conflict on another bot token -> must fail before connected()
        MockResponse::json(
            409,
            json!({"ok": false, "error_code": 409, "description": "Conflict: terminated by other getUpdates request"}),
        ),
        // 2. First healthy poll returns mixed batch:
        //    - 100: group chat (ignored)
        //    - 101: bot-authored private message (ignored)
        //    - 102: edited_message update with no message field (ignored)
        //    - 103: private /start from full-name + username user (retained)
        //    - 104: private message from anonymous numeric-only user (simulated retain failure!)
        //    - 105: private photo+caption from username-only user (must NOT be processed until reconnect!)
        MockResponse::json(
            200,
            json!({
                "ok": true,
                "result": [
                    {
                        "update_id": 100,
                        "message": {
                            "message_id": 1, "date": 1766350000,
                            "chat": {"id": -100123, "type": "supergroup"},
                            "from": {"id": 500, "is_bot": false, "first_name": "GroupUser"},
                            "text": "hello group"
                        }
                    },
                    {
                        "update_id": 101,
                        "message": {
                            "message_id": 2, "date": 1766350001,
                            "chat": {"id": 501, "type": "private"},
                            "from": {"id": 501, "is_bot": true, "first_name": "OtherBot"},
                            "text": "bot noise"
                        }
                    },
                    {
                        "update_id": 102,
                        "edited_message": {
                            "message_id": 3, "date": 1766350002,
                            "chat": {"id": 502, "type": "private"},
                            "from": {"id": 502, "is_bot": false, "first_name": "Editor"},
                            "text": "edited text"
                        }
                    },
                    {
                        "update_id": 103,
                        "message": {
                            "message_id": 10, "date": 1766350010,
                            "chat": {"id": 7001, "type": "private"},
                            "from": {"id": 7001, "is_bot": false, "first_name": "Ada", "last_name": "Lovelace", "username": "ada_l"},
                            "text": "/start"
                        }
                    },
                    {
                        "update_id": 104,
                        "message": {
                            "message_id": 11, "date": 1766350011,
                            "chat": {"id": 7002, "type": "private"},
                            "from": {"id": 7002, "is_bot": false, "first_name": ""},
                            "text": "Need invoice help"
                        }
                    },
                    {
                        "update_id": 105,
                        "message": {
                            "message_id": 12, "date": 1766350012,
                            "chat": {"id": 7003, "type": "private"},
                            "from": {"id": 7003, "is_bot": false, "first_name": "", "username": "only_handle"},
                            "caption": "Receipt attached",
                            "photo": [
                                {"file_id": "photo_small", "file_unique_id": "u_s", "width": 90, "height": 90, "file_size": 1000},
                                {"file_id": "photo_large", "file_unique_id": "u_l", "width": 1280, "height": 720, "file_size": 54000}
                            ]
                        }
                    }
                ]
            }),
        ),
        // 3. Reconnect poll (must send offset=104!) redelivers 104 and 105
        MockResponse::json(
            200,
            json!({
                "ok": true,
                "result": [
                    {
                        "update_id": 104,
                        "message": {
                            "message_id": 11, "date": 1766350011,
                            "chat": {"id": 7002, "type": "private"},
                            "from": {"id": 7002, "is_bot": false, "first_name": ""},
                            "text": "Need invoice help"
                        }
                    },
                    {
                        "update_id": 105,
                        "message": {
                            "message_id": 12, "date": 1766350012,
                            "chat": {"id": 7003, "type": "private"},
                            "from": {"id": 7003, "is_bot": false, "first_name": "", "username": "only_handle"},
                            "caption": "Receipt attached",
                            "photo": [
                                {"file_id": "photo_small", "file_unique_id": "u_s", "width": 90, "height": 90, "file_size": 1000},
                                {"file_id": "photo_large", "file_unique_id": "u_l", "width": 1280, "height": 720, "file_size": 54000}
                            ]
                        }
                    }
                ]
            }),
        ),
    ])));
    let queue_bg = Arc::clone(&batch_queue);
    let server = FakeTelegramServer::start(Arc::new(move |_req| {
        queue_bg
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| MockResponse::json(200, json!({"ok": true, "result": []})))
    }))
    .unwrap();

    let gate = make_gate();
    let ep = make_endpoint(
        &server.base_url,
        gate,
        CallMeter::new(),
        CallMode::LongLived,
    )
    .unwrap();
    let kind = TelegramKind::new(ep);
    let mut declared = Declared::default();
    declared.insert_text("bot_token", "${TG_TOKEN}");
    let secrets = MapSecrets(std::collections::HashMap::from([(
        "${TG_TOKEN}".into(),
        "42:TOKEN_RECOVERY".into(),
    )]));

    // 1. 409 Conflict fails before connected()
    let conflict_conn = kind.open("acme", "conflict", &declared, &secrets).unwrap();
    let conflict_inbox = RecordingInbox::new();
    let (_tx0, rx0) = watch::channel(false);
    let err = conflict_conn
        .listen(conflict_inbox.clone(), rx0)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("409"), "expected 409 error: {err}");
    assert_eq!(conflict_inbox.connected_count.load(Ordering::SeqCst), 0);

    // 2. Mid-batch retain failure stops at 104, preserves offset=104
    let conn1 = kind.open("acme", "support", &declared, &secrets).unwrap();
    let inbox = RecordingInbox::new();
    inbox.set_fail_on(Some("11"));
    let (_tx1, rx1) = watch::channel(false);
    let err = conn1.listen(inbox.clone(), rx1).await.unwrap_err();
    assert!(
        err.to_string()
            .contains("simulated JetStream retain outage")
    );
    assert_eq!(inbox.connected_count.load(Ordering::SeqCst), 1);
    assert_eq!(inbox.unretained_causes.lock().unwrap().len(), 1);
    assert_eq!(inbox.retained().len(), 1);
    assert_eq!(inbox.retained()[0].message, "10");
    assert_eq!(inbox.retained()[0].text, "/start");
    assert_eq!(
        inbox.retained()[0].sender_display.as_deref(),
        Some("Ada Lovelace (@ada_l)")
    );

    // Capture returns empty history with static fallback label (no unused display cache)
    let mut sel = NoopSelector { limit: None };
    let cap = conn1
        .capture("7001", "10", "/start", RequestContext::default(), &mut sel)
        .await
        .unwrap();
    assert_eq!(sel.limit, Some(0));
    assert_eq!(cap.display, None);
    assert_eq!(cap.fallback_label.as_deref(), Some("Telegram chat"));

    // 3. Reconnect with failure cleared must send offset=104 and deliver 104 & 105
    inbox.set_fail_on(None);
    let conn2 = kind.open("acme", "support", &declared, &secrets).unwrap();
    let (tx2, rx2) = watch::channel(false);
    let inbox_for_task = inbox.clone();
    let task = tokio::spawn(async move { conn2.listen(inbox_for_task, rx2).await });

    let deadline = Instant::now() + Duration::from_secs(5);
    while inbox.retained().len() < 3 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _ = tx2.send(true);
    task.await.unwrap().unwrap();

    let retained = inbox.retained();
    assert_eq!(retained.len(), 3);
    assert_eq!(retained[1].message, "11");
    assert_eq!(retained[1].sender, "7002");
    assert_eq!(retained[1].sender_display.as_deref(), Some("7002"));
    assert_eq!(retained[2].message, "12");
    assert_eq!(retained[2].sender_display.as_deref(), Some("@only_handle"));
    assert_eq!(retained[2].attachments.len(), 1);
    assert_eq!(retained[2].attachments[0].id, "u_l");
    assert_eq!(
        retained[2].attachments[0].locator.as_deref(),
        Some("photo_large")
    );
    assert!(
        !retained[2].attachments[0]
            .locator
            .as_deref()
            .unwrap()
            .contains("TOKEN")
    );

    // Verify reconnect getUpdates sent offset=104 (acknowledging <=103, not 104)
    let poll_reqs: Vec<Value> = server
        .requests()
        .into_iter()
        .filter(|r| r.path.contains("/bot42:TOKEN_RECOVERY/getUpdates"))
        .skip(1) // skip the 409 request (different connector, same token in test)
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect();
    assert!(
        poll_reqs.len() >= 2,
        "expected initial + reconnect polls: {poll_reqs:?}"
    );
    assert!(poll_reqs[0].get("offset").is_none());
    assert_eq!(
        poll_reqs[1].get("offset").and_then(Value::as_i64),
        Some(104)
    );
}

#[tokio::test]
async fn answer_formatting_fallback_closed_channel_and_typing() {
    let secret = "77:ANSWER_SECRET_TOKEN";
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_bg = Arc::clone(&calls);
    let server = FakeTelegramServer::start(Arc::new(move |req| {
        if req.path.ends_with("/sendChatAction") {
            return MockResponse::json(200, json!({"ok": true, "result": true}));
        }
        let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
        let chat_id = body.get("chat_id").and_then(Value::as_str).unwrap_or("");
        let parse_mode = body.get("parse_mode").and_then(Value::as_str);
        match chat_id {
            "1001" => {
                // First call with HTML fails with parse entities -> connector retries plain text
                if parse_mode == Some("HTML") {
                    calls_bg.fetch_add(1, Ordering::SeqCst);
                    MockResponse::json(
                        400,
                        json!({"ok": false, "error_code": 400, "description": "Bad Request: can't parse entities: unsupported tag"}),
                    )
                } else {
                    MockResponse::json(
                        200,
                        json!({"ok": true, "result": {"message_id": 55, "date": 1766351000, "chat": {"id": 1001, "type": "private"}}}),
                    )
                }
            }
            "1002" => MockResponse::json(
                403,
                json!({"ok": false, "error_code": 403, "description": "Forbidden: bot was blocked by the user"}),
            ),
            "1003" => MockResponse::json(
                403,
                json!({"ok": false, "error_code": 403, "description": "Forbidden: user is deactivated"}),
            ),
            "1004" => MockResponse::json(
                403,
                json!({"ok": false, "error_code": 403, "description": "Forbidden: bot can't initiate conversation with a user"}),
            ),
            "1005" => MockResponse::json(
                400,
                json!({"ok": false, "error_code": 400, "description": "Bad Request: chat not found"}),
            ),
            _ => MockResponse::json(
                200,
                json!({"ok": true, "result": {"message_id": 56, "date": 1766351001, "chat": {"id": 1000, "type": "private"}}}),
            ),
        }
    }))
    .unwrap();

    let meter = CallMeter::new();
    let ep = make_endpoint(
        &server.base_url,
        make_gate(),
        meter.clone(),
        CallMode::OneShot,
    )
    .unwrap();
    let conn = TelegramConnector::open_direct("acme", "support", ep, secret).unwrap();

    // Normal HTML render
    let receipt = conn
        .answer(
            "1000",
            "Hello **world** <tag>",
            None,
            RequestContext::default(),
        )
        .await
        .unwrap();
    assert_eq!(receipt.message_id.as_deref(), Some("56"));
    let first_body: Value = serde_json::from_str(&server.requests()[0].body).unwrap();
    assert_eq!(first_body["parse_mode"], "HTML");
    assert_eq!(first_body["text"], "Hello <b>world</b> &lt;tag&gt;");

    // Markup rejection -> single plain-text retry (both metered)
    let receipt2 = conn
        .answer("1001", "Check **bold**", None, RequestContext::default())
        .await
        .unwrap();
    assert_eq!(receipt2.message_id.as_deref(), Some("55"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Explicit blocked / deactivated -> ChannelClosed
    let err_blocked = conn
        .answer("1002", "hi", None, RequestContext::default())
        .await
        .unwrap_err();
    assert_eq!(err_blocked.disposition, AnswerDisposition::ChannelClosed);
    assert!(!err_blocked.to_string().contains(secret));

    let err_deact = conn
        .answer("1003", "hi", None, RequestContext::default())
        .await
        .unwrap_err();
    assert_eq!(err_deact.disposition, AnswerDisposition::ChannelClosed);

    // Generic 403 and 400 chat not found -> Other (NOT ChannelClosed!)
    let err_generic_403 = conn
        .answer("1004", "hi", None, RequestContext::default())
        .await
        .unwrap_err();
    assert_eq!(err_generic_403.disposition, AnswerDisposition::Other);

    let err_400 = conn
        .answer("1005", "hi", None, RequestContext::default())
        .await
        .unwrap_err();
    assert_eq!(err_400.disposition, AnswerDisposition::Other);

    // Status typing vs clear no-op
    let before = server.requests().len();
    let place = conn.place("1000", "1");
    conn.status(&place, None, RequestContext::default())
        .await
        .unwrap();
    assert_eq!(
        server.requests().len(),
        before,
        "clearing status must be a no-op"
    );
    conn.status(&place, Some("Working"), RequestContext::default())
        .await
        .unwrap();
    assert_eq!(server.requests().len(), before + 1);
    assert!(
        server
            .requests()
            .last()
            .unwrap()
            .path
            .ends_with("/sendChatAction")
    );

    // Meter recorded every request including the fallback retry
    let total_calls: u64 = meter.drain().counts.iter().map(|b| b.count).sum();
    assert_eq!(total_calls, server.requests().len() as u64);
}

#[tokio::test]
async fn fetch_attachment_enforces_size_path_and_redirect_bounds_without_leaking_token() {
    let secret = "88:FILE_SECRET_TOKEN";
    let server = FakeTelegramServer::start(Arc::new(|req| {
        if req.path.ends_with("/getFile") {
            let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let file_id = body["file_id"].as_str().unwrap_or("");
            match file_id {
                "good_voice" => MockResponse::json(
                    200,
                    json!({"ok": true, "result": {"file_id": "good_voice", "file_size": 11, "file_path": "voice/clip.ogg"}}),
                ),
                "bad_traversal" => MockResponse::json(
                    200,
                    json!({"ok": true, "result": {"file_id": "bad_traversal", "file_size": 10, "file_path": "../etc/passwd"}}),
                ),
                "redirect_file" => MockResponse::json(
                    200,
                    json!({"ok": true, "result": {"file_id": "redirect_file", "file_size": 10, "file_path": "docs/redir.pdf"}}),
                ),
                "too_big_api" => MockResponse::json(
                    400,
                    json!({"ok": false, "error_code": 400, "description": "Bad Request: file is too big"}),
                ),
                "stream_overflow" => MockResponse::json(
                    200,
                    json!({"ok": true, "result": {"file_id": "stream_overflow", "file_path": "docs/huge.bin"}}),
                ),
                _ => MockResponse::json(
                    404,
                    json!({"ok": false, "error_code": 404, "description": "Not Found"}),
                ),
            }
        } else if req
            .path
            .ends_with("/file/bot88:FILE_SECRET_TOKEN/voice/clip.ogg")
        {
            MockResponse::bytes(200, b"hello voice".to_vec())
        } else if req
            .path
            .ends_with("/file/bot88:FILE_SECRET_TOKEN/docs/redir.pdf")
        {
            MockResponse::bytes(302, Vec::new())
                .with_header("Location", "https://evil.example/steal")
        } else if req
            .path
            .ends_with("/file/bot88:FILE_SECRET_TOKEN/docs/huge.bin")
        {
            MockResponse::bytes(200, vec![b'A'; 64])
        } else {
            MockResponse::bytes(404, Vec::new())
        }
    }))
    .unwrap();

    let ep = make_endpoint(
        &server.base_url,
        make_gate(),
        CallMeter::new(),
        CallMode::OneShot,
    )
    .unwrap();
    let conn = TelegramConnector::open_direct("acme", "support", ep, secret).unwrap();

    // Happy path
    let att = Attachment {
        id: "u1".into(),
        name: "voice.ogg".into(),
        media_type: "audio/ogg".into(),
        size: Some(11),
        locator: Some("good_voice".into()),
    };
    let fetched = conn
        .fetch_attachment("7001", "1", &att, 1024, RequestContext::default())
        .await
        .unwrap();
    assert_eq!(fetched.bytes, b"hello voice");

    // Pre-check size before getFile
    let pre_big = Attachment {
        size: Some(2048),
        ..att.clone()
    };
    let reqs_before = server.requests().len();
    assert_eq!(
        conn.fetch_attachment("7001", "1", &pre_big, 1024, RequestContext::default())
            .await
            .unwrap_err(),
        AttachmentFetchError::TooLarge
    );
    assert_eq!(
        server.requests().len(),
        reqs_before,
        "oversized attachment must fail before getFile"
    );

    // Traversal rejected
    let trav = Attachment {
        size: None,
        locator: Some("bad_traversal".into()),
        ..att.clone()
    };
    assert_eq!(
        conn.fetch_attachment("7001", "1", &trav, 1024, RequestContext::default())
            .await
            .unwrap_err(),
        AttachmentFetchError::NotPermitted
    );

    // Redirect rejected (never follows to external host)
    let redir = Attachment {
        size: None,
        locator: Some("redirect_file".into()),
        ..att.clone()
    };
    assert_eq!(
        conn.fetch_attachment("7001", "1", &redir, 1024, RequestContext::default())
            .await
            .unwrap_err(),
        AttachmentFetchError::NotPermitted
    );

    // Telegram "file is too big" -> TooLarge
    let api_big = Attachment {
        size: None,
        locator: Some("too_big_api".into()),
        ..att.clone()
    };
    assert_eq!(
        conn.fetch_attachment("7001", "1", &api_big, 1024, RequestContext::default())
            .await
            .unwrap_err(),
        AttachmentFetchError::TooLarge
    );

    // Streaming overflow -> TooLarge
    let stream_big = Attachment {
        size: None,
        locator: Some("stream_overflow".into()),
        ..att
    };
    assert_eq!(
        conn.fetch_attachment("7001", "1", &stream_big, 32, RequestContext::default())
            .await
            .unwrap_err(),
        AttachmentFetchError::TooLarge
    );
}

#[tokio::test]
async fn multi_bot_rate_limits_and_unsupported_workspace_ops_are_isolated() {
    let server = FakeTelegramServer::start(Arc::new(|req| {
        if req.path.contains("/bot1:SALES/") {
            MockResponse::json(
                429,
                json!({
                    "ok": false,
                    "error_code": 429,
                    "description": "Too Many Requests: retry after 30",
                    "parameters": {"retry_after": 30}
                }),
            )
        } else {
            MockResponse::json(
                200,
                json!({"ok": true, "result": {"message_id": 1, "date": 1766352000, "chat": {"id": 50, "type": "private"}}}),
            )
        }
    }))
    .unwrap();

    let shared_gate = make_gate();
    let ep = make_endpoint(
        &server.base_url,
        shared_gate,
        CallMeter::new(),
        CallMode::LongLived,
    )
    .unwrap();
    let sales = TelegramConnector::open_direct("acme", "sales", ep.clone(), "1:SALES").unwrap();
    let support = TelegramConnector::open_direct("acme", "support", ep, "2:SUPPORT").unwrap();

    // 429 with JSON retry_after=30 pauses ONLY sales
    let err = sales
        .turn_away("50", "refused", RequestContext::default())
        .await
        .unwrap_err();
    assert!(err.wait.is_some(), "expected outside-gate wait on 429");
    let sales_reqs_after_429 = server.requests().len();
    // Second immediate call on sales is held by Gate without hitting wire
    let err2 = sales
        .turn_away("50", "refused", RequestContext::default())
        .await
        .unwrap_err();
    assert!(err2.wait.is_some());
    assert_eq!(server.requests().len(), sales_reqs_after_429);

    // Support bot on same company & shared Gate succeeds immediately
    support
        .turn_away("50", "refused", RequestContext::default())
        .await
        .unwrap();

    // Unsupported workspace operations and admit make ZERO Telegram HTTP calls
    let reqs_before = server.requests().len();
    assert_eq!(support.admit("7001").await, Admission::NotOwn);
    assert!(support.list_members().await.is_err());
    assert!(support.list_channels().await.is_err());
    assert!(
        support
            .resolve_target(
                &TargetSpec::Channel("general".into()),
                instrukt_connector::RequestContext::default(),
            )
            .await
            .is_err()
    );
    assert!(
        support
            .direct_message("7001", "hi", RequestContext::default())
            .await
            .is_err()
    );
    assert!(!support.supports_scheduled_messages());
    assert!(
        support
            .schedule_message("50", "hi", Timestamp::now())
            .await
            .is_err()
    );
    assert!(support.list_scheduled_messages(None).await.is_err());
    assert!(support.cancel_scheduled_message("1", None).await.is_err());
    assert!(
        support
            .react(
                &MessageAddress {
                    conversation: "50".into(),
                    message: "1".into(),
                },
                None,
                RequestContext::default(),
            )
            .await
            .is_err()
    );
    assert!(
        support
            .read_back_page(Timestamp::now(), None)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(server.requests().len(), reqs_before);
}
