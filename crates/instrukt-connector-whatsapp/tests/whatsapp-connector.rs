//! Integration and contract tests for `instrukt-connector-whatsapp` covering
//! Meta webhook verification handshakes, HMAC-SHA256 batch delivery intake,
//! phone-number scoping, fail-closed internal admission, two-step HTTPS media
//! download SSRF/size bounds, multi-connector rate-limit isolation, Markdown
//! adaptation, typing indicators, unsupported workspace ops, and 24-hour
//! customer-service window expiry (`131047`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use instrukt_connector::{
    Admission, AnswerDisposition, Attachment, AttachmentFetchError, CallMode, ConnectorError,
    ContextDecision, ContextSelector, Declared, EarlierFact, IngressHttpRequest, IngressOutcome,
    IngressRoute, IngressSecrets, IngressVerifyError, Kind, MessageAddress, PermissionCheck,
    RequestContext, SecretResolver, TargetSpec,
};
use instrukt_connector_whatsapp::{
    API_URL_SETTING, LOOPBACK_TARGET_HOST_HEADER, LOOPBACK_TARGET_SCHEME_HEADER,
    WHATSAPP_DECLARATION, WhatsAppKind, format_markdown_for_whatsapp, validate_approved_media_url,
};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use serde_json::{Value, json};
use sha2::Sha256;
use tiny_http::{Header, Response, Server};

type HmacSha256 = Hmac<Sha256>;

const PHONE_A: &str = "15550001111";
const PHONE_B: &str = "15550002222";
const TOKEN_A: &str = "meta-secret-token-alpha";
const TOKEN_B: &str = "meta-secret-token-beta";
const APP_SECRET_A: &str = "app-secret-alpha-current";
const APP_SECRET_A_PREV: &str = "app-secret-alpha-previous";
const VERIFY_TOKEN_A: &str = "verify-token-alpha-123";
const APP_SECRET_B: &str = "app-secret-beta-current";
const VERIFY_TOKEN_B: &str = "verify-token-beta-456";

struct MapSecrets(BTreeMap<String, String>);

impl SecretResolver for MapSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        self.0
            .get(reference)
            .cloned()
            .ok_or_else(|| ConnectorError::new(format!("missing secret {reference}")))
    }
}

struct RecordedRequest {
    method: String,
    url: String,
    authorization: Option<String>,
    target_host: Option<String>,
    target_scheme: Option<String>,
    body: Vec<u8>,
}

type Responder =
    Arc<dyn Fn(&RecordedRequest) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync + 'static>;

struct FakeMetaServer {
    base_url: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    call_count: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FakeMetaServer {
    fn start(responder: Responder) -> Result<Self, Box<dyn std::error::Error>> {
        let server =
            Server::http("127.0.0.1:0").map_err(|e| format!("bind loopback test server: {e}"))?;
        let port = server.server_addr().to_ip().ok_or("loopback ip")?.port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let call_count = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));

        let reqs_bg = Arc::clone(&requests);
        let count_bg = Arc::clone(&call_count);
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match server.recv_timeout(Duration::from_millis(25)) {
                    Ok(Some(mut req)) => {
                        let mut body = Vec::new();
                        let _ = req.as_reader().read_to_end(&mut body);
                        let mut auth = None;
                        let mut target_host = None;
                        let mut target_scheme = None;
                        for h in req.headers() {
                            let name = h.field.as_str().as_str();
                            let val = h.value.as_str().to_owned();
                            if name.eq_ignore_ascii_case("authorization") {
                                auth = Some(val);
                            } else if name.eq_ignore_ascii_case(LOOPBACK_TARGET_HOST_HEADER) {
                                target_host = Some(val);
                            } else if name.eq_ignore_ascii_case(LOOPBACK_TARGET_SCHEME_HEADER) {
                                target_scheme = Some(val);
                            }
                        }
                        let recorded = RecordedRequest {
                            method: req.method().as_str().to_owned(),
                            url: req.url().to_owned(),
                            authorization: auth,
                            target_host,
                            target_scheme,
                            body,
                        };
                        let (status, headers, resp_body) = responder(&recorded);
                        count_bg.fetch_add(1, Ordering::SeqCst);
                        reqs_bg
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(recorded);

                        let mut response = Response::from_data(resp_body).with_status_code(status);
                        for (k, v) in headers {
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
            base_url: format!("http://127.0.0.1:{port}"),
            requests,
            call_count,
            stop,
            handle: Some(handle),
        })
    }

    fn count(&self) -> usize {
        self.call_count.load(Ordering::SeqCst)
    }

    fn recorded(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|r| {
                json!({
                    "method": r.method,
                    "url": r.url,
                    "authorization": r.authorization,
                    "target_host": r.target_host,
                    "target_scheme": r.target_scheme,
                    "body": serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null),
                })
            })
            .collect()
    }
}

impl Drop for FakeMetaServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn fixed_clock() -> Arc<dyn Fn() -> Timestamp + Send + Sync> {
    let ts = Timestamp::from_second(1_766_318_400).unwrap_or(Timestamp::UNIX_EPOCH);
    Arc::new(move || ts)
}

fn build_kind(
    base_url: Option<&str>,
    gate: Gate,
    meter: CallMeter,
) -> Result<Box<dyn Kind>, ConnectorError> {
    let base = base_url.map(str::to_owned);
    WhatsAppKind::build(
        &move |key| {
            if key == API_URL_SETTING {
                base.clone()
            } else {
                None
            }
        },
        gate,
        meter,
        "test.whatsapp",
        CallMode::LongLived,
    )
}

fn declared_for(phone_id: &str, suffix: &str) -> (Declared, MapSecrets) {
    let mut declared = Declared::default();
    declared.insert_text("phone_number_id", phone_id);
    declared.insert_text("access_token", &format!("${{WA_TOKEN_{suffix}}}"));
    declared.insert_text("app_secret", &format!("${{WA_SECRET_{suffix}}}"));
    declared.insert_text("verify_token", &format!("${{WA_VERIFY_{suffix}}}"));
    let mut secrets = BTreeMap::new();
    secrets.insert(
        format!("${{WA_TOKEN_{suffix}}}"),
        if suffix == "A" {
            TOKEN_A.to_owned()
        } else {
            TOKEN_B.to_owned()
        },
    );
    secrets.insert(
        format!("${{WA_SECRET_{suffix}}}"),
        if suffix == "A" {
            APP_SECRET_A.to_owned()
        } else {
            APP_SECRET_B.to_owned()
        },
    );
    secrets.insert(
        format!("${{WA_VERIFY_{suffix}}}"),
        if suffix == "A" {
            VERIFY_TOKEN_A.to_owned()
        } else {
            VERIFY_TOKEN_B.to_owned()
        },
    );
    (declared, MapSecrets(secrets))
}

fn sign_body(secret: &str, body: &[u8]) -> String {
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return String::new();
    };
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

fn route_and_secrets(
    connector: &str,
    phone_id: &str,
    app_secret: &str,
    prev_secret: Option<&str>,
    verify_token: &str,
) -> (BTreeMap<String, String>, String, IngressSecrets) {
    let mut reg = BTreeMap::new();
    reg.insert("phone_number_id".to_owned(), phone_id.to_owned());
    let canonical = instrukt_connector::canonical_registration("whatsapp", &reg);
    let mut sec = BTreeMap::new();
    sec.insert("app_secret".to_owned(), app_secret.to_owned());
    sec.insert("verify_token".to_owned(), verify_token.to_owned());
    if let Some(prev) = prev_secret {
        sec.insert("previous_app_secret".to_owned(), prev.to_owned());
    }
    let _ = connector;
    (reg, canonical, IngressSecrets::new(sec))
}

// spec: project/instrukt/spec/feature/company/whatsapp-conversations UC-WA1
#[tokio::test]
async fn handshake_accepts_matching_verify_token_and_rejects_mismatches_or_malformed_queries() {
    let clock = fixed_clock();
    let gate = Gate::new(
        Arc::clone(&clock),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter = CallMeter::new();
    let kind = build_kind(None, gate, meter).expect("build kind");

    let (reg, canonical, secrets) =
        route_and_secrets("whatsapp", PHONE_A, APP_SECRET_A, None, VERIFY_TOKEN_A);
    let route = IngressRoute {
        kind: "whatsapp",
        connector: "whatsapp",
        registration: &reg,
        canonical_registration: &canonical,
    };

    // Valid subscription verification handshake returns only the exact challenge.
    let valid_query = format!(
        "hub.mode=subscribe&hub.verify_token={VERIFY_TOKEN_A}&hub.challenge=challenge-987654321"
    );
    let ok = kind
        .verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Handshake {
                query: &valid_query,
            },
        )
        .await
        .expect("valid handshake must succeed");
    match ok {
        IngressOutcome::Challenge(challenge) => {
            assert_eq!(challenge, "challenge-987654321");
            assert!(!challenge.contains(VERIFY_TOKEN_A));
        }
        other => panic!("expected Challenge, got {other:?}"),
    }

    // Wrong verify token fails Unauthorized without echoing challenge or secret.
    let bad_token_query =
        "hub.mode=subscribe&hub.verify_token=wrong-token&hub.challenge=secret-challenge-abc";
    let err = kind
        .verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Handshake {
                query: bad_token_query,
            },
        )
        .await
        .expect_err("mismatched verify token must fail");
    assert!(matches!(err, IngressVerifyError::Unauthorized(_)));
    let rendered = err.to_string();
    assert!(!rendered.contains("secret-challenge-abc"));
    assert!(!rendered.contains(VERIFY_TOKEN_A));

    // Missing required parameter, duplicate parameter, unexpected parameter, wrong mode, control char.
    for bad_query in [
        format!("hub.verify_token={VERIFY_TOKEN_A}&hub.challenge=abc"),
        "hub.mode=subscribe&hub.challenge=abc".to_owned(),
        format!("hub.mode=subscribe&hub.verify_token={VERIFY_TOKEN_A}"),
        format!("hub.mode=unsubscribe&hub.verify_token={VERIFY_TOKEN_A}&hub.challenge=abc"),
        format!(
            "hub.mode=subscribe&hub.verify_token={VERIFY_TOKEN_A}&hub.verify_token={VERIFY_TOKEN_A}&hub.challenge=abc"
        ),
        format!("hub.mode=subscribe&hub.verify_token={VERIFY_TOKEN_A}&hub.challenge=abc&extra=1"),
        format!("hub.mode=subscribe&hub.verify_token={VERIFY_TOKEN_A}&hub.challenge=abc%0Adef"),
    ] {
        let err = kind
            .verify_ingress(
                route,
                &secrets,
                IngressHttpRequest::Handshake { query: &bad_query },
            )
            .await
            .expect_err(&format!("handshake should reject query: {bad_query}"));
        let msg = err.to_string();
        assert!(!msg.contains(VERIFY_TOKEN_A));
        assert!(!msg.contains("abc"));
    }
}

// spec: project/instrukt/spec/feature/company/whatsapp-conversations UC-WA2
#[tokio::test]
async fn signed_webhook_accepts_batch_and_rotates_secret_while_rejecting_unsigned_or_wrong_phone() {
    let clock = fixed_clock();
    let gate = Gate::new(
        Arc::clone(&clock),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter = CallMeter::new();
    let kind = build_kind(None, gate, meter).expect("build kind");

    let (reg, canonical, secrets) = route_and_secrets(
        "whatsapp",
        PHONE_A,
        APP_SECRET_A,
        Some(APP_SECRET_A_PREV),
        VERIFY_TOKEN_A,
    );
    let route = IngressRoute {
        kind: "whatsapp",
        connector: "whatsapp",
        registration: &reg,
        canonical_registration: &canonical,
    };

    // Multi-message batch (text + voice note + image with caption + ignored group message).
    let batch_body = serde_json::to_vec(&json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "id": "WABA-1",
            "changes": [{
                "field": "messages",
                "value": {
                    "messaging_product": "whatsapp",
                    "metadata": {
                        "display_phone_number": "15550001111",
                        "phone_number_id": PHONE_A
                    },
                    "contacts": [{
                        "profile": { "name": "Customer Example" },
                        "wa_id": "31612345678"
                    }],
                    "messages": [
                        {
                            "from": "31612345678",
                            "id": "wamid.msg1",
                            "timestamp": "1766318400",
                            "type": "text",
                            "text": { "body": "Hello support!" }
                        },
                        {
                            "from": "31612345678",
                            "id": "wamid.msg2",
                            "timestamp": "1766318405",
                            "type": "audio",
                            "audio": { "id": "media-voice-1", "mime_type": "audio/ogg; codecs=opus", "voice": true }
                        },
                        {
                            "from": "31699998888",
                            "id": "wamid.msg3",
                            "timestamp": "1766318410",
                            "type": "image",
                            "image": { "id": "media-img-1", "mime_type": "image/jpeg", "caption": "My invoice" }
                        },
                        {
                            "from": "31612345678",
                            "group_id": "120363000000000000@g.us",
                            "id": "wamid.group1",
                            "timestamp": "1766318415",
                            "type": "text",
                            "text": { "body": "Ignored group message" }
                        }
                    ]
                }
            }]
        }]
    }))
    .expect("encode batch");

    let sig = sign_body(APP_SECRET_A, &batch_body);
    let headers = vec![("X-Hub-Signature-256".to_owned(), sig.clone())];
    let outcome = kind
        .verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Delivery {
                headers: &headers,
                body: &batch_body,
            },
        )
        .await
        .expect("signed batch must succeed");

    let messages = match outcome {
        IngressOutcome::Messages(msgs) => msgs,
        other => panic!("expected Messages, got {other:?}"),
    };
    assert_eq!(messages.len(), 3, "group message must be ignored");
    assert_eq!(messages[0].conversation, "31612345678");
    assert_eq!(messages[0].sender, "31612345678");
    assert_eq!(
        messages[0].sender_display.as_deref(),
        Some("Customer Example")
    );
    assert_eq!(messages[0].message, "wamid.msg1");
    assert_eq!(messages[0].text, "Hello support!");
    assert!(messages[0].is_direct);
    assert_eq!(
        messages[0].registration.as_deref(),
        Some(canonical.as_str())
    );
    assert!(messages[0].reply_reference.is_some());

    assert_eq!(messages[1].message, "wamid.msg2");
    assert_eq!(messages[1].attachments.len(), 1);
    assert_eq!(messages[1].attachments[0].media_type, "audio/ogg");
    assert_eq!(
        messages[1].attachments[0].locator.as_deref(),
        Some("media-voice-1")
    );

    assert_eq!(messages[2].message, "wamid.msg3");
    assert_eq!(messages[2].sender_display.as_deref(), Some("31699998888"));
    assert_eq!(messages[2].text, "My invoice");
    assert_eq!(messages[2].attachments[0].media_type, "image/jpeg");

    // Previous app_secret is accepted during rotation.
    let prev_sig = sign_body(APP_SECRET_A_PREV, &batch_body);
    let prev_headers = vec![("x-hub-signature-256".to_owned(), prev_sig)];
    let rotated = kind
        .verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Delivery {
                headers: &prev_headers,
                body: &batch_body,
            },
        )
        .await
        .expect("previous_app_secret must validate");
    assert!(matches!(rotated, IngressOutcome::Messages(m) if m.len() == 3));

    // Status-only callback acknowledges cleanly as Ignored.
    let status_body = serde_json::to_vec(&json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "id": "WABA-1",
            "changes": [{
                "field": "messages",
                "value": {
                    "messaging_product": "whatsapp",
                    "metadata": { "phone_number_id": PHONE_A },
                    "statuses": [{
                        "id": "wamid.sent1",
                        "status": "delivered",
                        "timestamp": "1766318500",
                        "recipient_id": "31612345678"
                    }]
                }
            }]
        }]
    }))
    .expect("encode status");
    let status_sig = sign_body(APP_SECRET_A, &status_body);
    let status_outcome = kind
        .verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Delivery {
                headers: &[("X-Hub-Signature-256".to_owned(), status_sig)],
                body: &status_body,
            },
        )
        .await
        .expect("status callback must succeed");
    assert!(matches!(status_outcome, IngressOutcome::Ignored));

    // Missing, duplicate, malformed, or wrong signatures fail Unauthorized.
    assert!(matches!(
        kind.verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Delivery {
                headers: &[],
                body: &batch_body,
            }
        )
        .await,
        Err(IngressVerifyError::Unauthorized(_))
    ));
    assert!(matches!(
        kind.verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Delivery {
                headers: &[
                    ("X-Hub-Signature-256".to_owned(), sig.clone()),
                    ("x-hub-signature-256".to_owned(), sig.clone()),
                ],
                body: &batch_body,
            }
        )
        .await,
        Err(IngressVerifyError::Unauthorized(_))
    ));
    let wrong_sig = sign_body("wrong-secret", &batch_body);
    let err = kind
        .verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Delivery {
                headers: &[("X-Hub-Signature-256".to_owned(), wrong_sig)],
                body: &batch_body,
            },
        )
        .await
        .expect_err("wrong signature must fail");
    assert!(matches!(err, IngressVerifyError::Unauthorized(_)));
    assert!(!err.to_string().contains(APP_SECRET_A));

    // Multi-change payload where the second change targets PHONE_B rejects the entire payload (no prefix accepted).
    let mixed_phone_body = serde_json::to_vec(&json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "id": "WABA-1",
            "changes": [
                {
                    "field": "messages",
                    "value": {
                        "metadata": { "phone_number_id": PHONE_A },
                        "messages": [{
                            "from": "31612345678",
                            "id": "wamid.ok-prefix",
                            "timestamp": "1766318400",
                            "type": "text",
                            "text": { "body": "Must not leak prefix" }
                        }]
                    }
                },
                {
                    "field": "messages",
                    "value": {
                        "metadata": { "phone_number_id": PHONE_B },
                        "messages": [{
                            "from": "31612345678",
                            "id": "wamid.wrong-phone",
                            "timestamp": "1766318401",
                            "type": "text",
                            "text": { "body": "Wrong business number" }
                        }]
                    }
                }
            ]
        }]
    }))
    .expect("encode mixed phone payload");
    let mixed_sig = sign_body(APP_SECRET_A, &mixed_phone_body);
    let err = kind
        .verify_ingress(
            route,
            &secrets,
            IngressHttpRequest::Delivery {
                headers: &[("X-Hub-Signature-256".to_owned(), mixed_sig)],
                body: &mixed_phone_body,
            },
        )
        .await
        .expect_err("wrong phone_number_id in any change must reject entire batch");
    assert!(matches!(err, IngressVerifyError::Unauthorized(_)));
}

// spec: project/instrukt/spec/feature/company/whatsapp-conversations UC-WA3
#[tokio::test]
async fn internal_admission_fails_closed_with_zero_meta_calls_and_media_enforces_ssrf_and_caps() {
    let server = FakeMetaServer::start(Arc::new(|req| {
        if req.url.starts_with("/v22.0/media-ok?") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                serde_json::to_vec(&json!({
                    "url": "https://lookaside.fbsbx.com/whatsapp_business/attachments/?mid=123",
                    "mime_type": "audio/ogg",
                    "file_size": 11
                }))
                .expect("json"),
            );
        }
        if req.url.starts_with("/whatsapp_business/attachments/") {
            return (
                200,
                vec![("Content-Type".into(), "audio/ogg; codecs=opus".into())],
                b"hello-audio".to_vec(),
            );
        }
        if req.url.starts_with("/v22.0/media-ssrf?") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                serde_json::to_vec(&json!({
                    "url": "https://evil.example.com/steal-bearer-token",
                    "mime_type": "audio/ogg",
                    "file_size": 10
                }))
                .expect("json"),
            );
        }
        if req.url.starts_with("/v22.0/media-redirect?") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                serde_json::to_vec(&json!({
                    "url": "https://lookaside.fbsbx.com/redirect-hop",
                    "mime_type": "audio/ogg",
                    "file_size": 10
                }))
                .expect("json"),
            );
        }
        if req.url == "/redirect-hop" {
            return (
                302,
                vec![("Location".into(), "https://evil.example.com/leak".into())],
                Vec::new(),
            );
        }
        if req.url.starts_with("/v22.0/media-big?") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                serde_json::to_vec(&json!({
                    "url": "https://lookaside.fbsbx.com/should-never-fetch",
                    "mime_type": "audio/ogg",
                    "file_size": 999_999
                }))
                .expect("json"),
            );
        }
        (404, vec![], b"{}".to_vec())
    }))
    .expect("start server");

    let clock = fixed_clock();
    let gate = Gate::new(
        Arc::clone(&clock),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter = CallMeter::new();
    let kind = build_kind(Some(&server.base_url), gate, meter).expect("build kind");
    let (declared, secrets) = declared_for(PHONE_A, "A");
    let connector = kind
        .open("acme", "whatsapp", &declared, &secrets)
        .expect("open connector");

    // Internal admission fails closed unconditionally with zero Meta API calls.
    assert_eq!(connector.admit("31612345678").await, Admission::NotOwn);
    assert_eq!(server.count(), 0);

    // Produce a verified ReplyReferenceEnvelope via verify_ingress.
    let (reg, canonical, ingress_secrets) =
        route_and_secrets("whatsapp", PHONE_A, APP_SECRET_A, None, VERIFY_TOKEN_A);
    let route = IngressRoute {
        kind: "whatsapp",
        connector: "whatsapp",
        registration: &reg,
        canonical_registration: &canonical,
    };
    let body = serde_json::to_vec(&json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "field": "messages",
                "value": {
                    "metadata": { "phone_number_id": PHONE_A },
                    "messages": [{
                        "from": "31612345678",
                        "id": "wamid.att1",
                        "timestamp": "1766318400",
                        "type": "audio",
                        "audio": { "id": "media-ok", "mime_type": "audio/ogg", "voice": true }
                    }]
                }
            }]
        }]
    }))
    .expect("json");
    let sig = sign_body(APP_SECRET_A, &body);
    let IngressOutcome::Messages(msgs) = kind
        .verify_ingress(
            route,
            &ingress_secrets,
            IngressHttpRequest::Delivery {
                headers: &[("X-Hub-Signature-256".to_owned(), sig)],
                body: &body,
            },
        )
        .await
        .expect("verified")
    else {
        panic!("expected message");
    };
    let incoming = &msgs[0];
    let ctx = RequestContext::new(
        incoming.registration.as_deref(),
        incoming.reply_reference.as_deref(),
    );

    // Approved Meta CDN two-step download succeeds and preserves original target host header.
    let fetched = connector
        .fetch_attachment(
            "31612345678",
            "wamid.att1",
            &incoming.attachments[0],
            1024,
            ctx,
        )
        .await
        .expect("approved media fetch must succeed");
    assert_eq!(fetched.bytes, b"hello-audio");
    assert_eq!(fetched.media_type.as_deref(), Some("audio/ogg"));
    let reqs = server.recorded();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["target_host"], "graph.facebook.com");
    assert_eq!(reqs[1]["target_host"], "lookaside.fbsbx.com");
    assert_eq!(reqs[1]["target_scheme"], "https");

    // SSRF host rejected BEFORE any download request is made.
    let ssrf_att = Attachment {
        id: "media-ssrf".into(),
        name: "voice.ogg".into(),
        media_type: "audio/ogg".into(),
        size: None,
        locator: Some("media-ssrf".into()),
    };
    let before = server.count();
    let err = connector
        .fetch_attachment("31612345678", "wamid.att1", &ssrf_att, 1024, ctx)
        .await
        .expect_err("unapproved CDN host must be refused");
    assert!(matches!(err, AttachmentFetchError::NotPermitted));
    assert_eq!(server.count(), before + 1, "must not follow unapproved URL");

    // 302 redirect on CDN fails closed without following redirect.
    let redir_att = Attachment {
        id: "media-redirect".into(),
        name: "voice.ogg".into(),
        media_type: "audio/ogg".into(),
        size: None,
        locator: Some("media-redirect".into()),
    };
    let err = connector
        .fetch_attachment("31612345678", "wamid.att1", &redir_att, 1024, ctx)
        .await
        .expect_err("redirect must fail closed");
    assert!(matches!(err, AttachmentFetchError::NotPermitted));

    // Upfront file_size > max_bytes refuses TooLarge BEFORE issuing CDN download.
    let big_att = Attachment {
        id: "media-big".into(),
        name: "voice.ogg".into(),
        media_type: "audio/ogg".into(),
        size: None,
        locator: Some("media-big".into()),
    };
    let before_big = server.count();
    let err = connector
        .fetch_attachment("31612345678", "wamid.att1", &big_att, 1024, ctx)
        .await
        .expect_err("oversized file_size must refuse TooLarge");
    assert!(matches!(err, AttachmentFetchError::TooLarge));
    assert_eq!(
        server.count(),
        before_big + 1,
        "must not download CDN bytes when file_size exceeds max_bytes"
    );

    // Direct URL allowlist validation unit checks.
    assert!(validate_approved_media_url("http://lookaside.fbsbx.com/a").is_err());
    assert!(validate_approved_media_url("https://127.0.0.1/a").is_err());
    assert!(validate_approved_media_url("https://user:pass@lookaside.fbsbx.com/a").is_err());
    assert!(validate_approved_media_url("https://notlookaside.fbsbx.com.evil.com/a").is_err());
    assert!(validate_approved_media_url("https://media.whatsapp.net/file").is_ok());
}

// spec: project/instrukt/spec/feature/company/whatsapp-conversations UC-WA5
#[tokio::test]
async fn multiple_named_whatsapp_connectors_isolate_identities_tokens_and_rate_limits() {
    let server = FakeMetaServer::start(Arc::new(|req| {
        if req.url == format!("/v22.0/{PHONE_A}/messages") {
            return (
                429,
                vec![
                    ("Content-Type".into(), "application/json".into()),
                    ("Retry-After".into(), "30".into()),
                ],
                serde_json::to_vec(&json!({
                    "error": { "code": 130429, "message": "Rate limit hit on sales number" }
                }))
                .expect("json"),
            );
        }
        if req.url == format!("/v22.0/{PHONE_B}/messages") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                serde_json::to_vec(&json!({
                    "messages": [{ "id": "wamid.support-reply-1" }]
                }))
                .expect("json"),
            );
        }
        (404, vec![], b"{}".to_vec())
    }))
    .expect("start server");

    let clock = fixed_clock();
    let gate = Gate::new(
        Arc::clone(&clock),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter = CallMeter::new();
    let kind = build_kind(Some(&server.base_url), gate, meter).expect("build kind");

    let (decl_a, sec_a) = declared_for(PHONE_A, "A");
    let (decl_b, sec_b) = declared_for(PHONE_B, "B");

    let sales = kind
        .open("acme", "sales_wa", &decl_a, &sec_a)
        .expect("open sales_wa");
    let support = kind
        .open("acme", "support_wa", &decl_b, &sec_b)
        .expect("open support_wa");

    let make_ctx = |phone_id: &str, wa_id: &str| {
        let mut reg = BTreeMap::new();
        reg.insert("phone_number_id".to_owned(), phone_id.to_owned());
        let canonical = instrukt_connector::canonical_registration("whatsapp", &reg);
        let dest = serde_json::to_string(&json!({
            "wa_id": wa_id,
            "phone_number_id": phone_id
        }))
        .expect("dest");
        let env = instrukt_connector::ReplyReferenceEnvelope {
            version: instrukt_connector::REPLY_REFERENCE_VERSION,
            registration: canonical.clone(),
            conversation: wa_id.to_owned(),
            activity_at: "2026-12-21T12:00:00Z".parse().expect("ts"),
            destination: dest,
        };
        (canonical, serde_json::to_string(&env).expect("env"))
    };

    let (reg_a, ref_a) = make_ctx(PHONE_A, "31611111111");
    let (reg_b, ref_b) = make_ctx(PHONE_B, "31622222222");

    // Cross-connector reply reference is refused before making any HTTP call.
    let cross_err = sales
        .answer(
            "31622222222",
            "Cross post must fail",
            None,
            RequestContext::new(Some(&reg_b), Some(&ref_b)),
        )
        .await
        .expect_err("sales_wa must reject support_wa reply reference");
    assert_eq!(cross_err.disposition, AnswerDisposition::Other);
    assert_eq!(server.count(), 0);

    // sales_wa hits Meta 429 and enters cooldown.
    let rate_err = sales
        .answer(
            "31611111111",
            "Sales reply",
            None,
            RequestContext::new(Some(&reg_a), Some(&ref_a)),
        )
        .await
        .expect_err("sales_wa 429 must fail");
    assert_eq!(rate_err.disposition, AnswerDisposition::Other);
    assert_eq!(server.count(), 1);

    // Second sales_wa call is held by its gate cooldown without hitting Meta again.
    let _ = sales
        .answer(
            "31611111111",
            "Sales retry during cooldown",
            None,
            RequestContext::new(Some(&reg_a), Some(&ref_a)),
        )
        .await
        .expect_err("sales_wa must stay cooled down");
    assert_eq!(
        server.count(),
        1,
        "sales_wa cooldown must suppress wire call"
    );

    // support_wa posts immediately through PHONE_B with TOKEN_B without being blocked by sales_wa.
    let receipt = support
        .answer(
            "31622222222",
            "Support **bold** answer",
            None,
            RequestContext::new(Some(&reg_b), Some(&ref_b)),
        )
        .await
        .expect("support_wa must not be blocked by sales_wa cooldown");
    assert_eq!(receipt.message_id.as_deref(), Some("wamid.support-reply-1"));
    assert_eq!(server.count(), 2);

    let reqs = server.recorded();
    assert_eq!(
        reqs[0]["authorization"].as_str(),
        Some(format!("Bearer {TOKEN_A}").as_str())
    );
    assert_eq!(
        reqs[1]["authorization"].as_str(),
        Some(format!("Bearer {TOKEN_B}").as_str())
    );
    assert_eq!(reqs[1]["body"]["to"], "31622222222");
    assert_eq!(reqs[1]["body"]["text"]["body"], "Support *bold* answer");
}

// spec: project/instrukt/spec/feature/company/whatsapp-conversations UC-WA6
#[tokio::test]
async fn meta_error_131047_maps_to_non_retryable_reply_window_expired() {
    let server = FakeMetaServer::start(Arc::new(|req| {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        if body["to"] == "31644440001" {
            return (
                400,
                vec![("Content-Type".into(), "application/json".into())],
                serde_json::to_vec(&json!({
                    "error": {
                        "message": "Re-engagement message",
                        "type": "OAuthException",
                        "code": 131047,
                        "error_subcode": 2494073
                    }
                }))
                .expect("json"),
            );
        }
        (
            400,
            vec![("Content-Type".into(), "application/json".into())],
            serde_json::to_vec(&json!({
                "error": {
                    "message": "Invalid parameter",
                    "code": 100
                }
            }))
            .expect("json"),
        )
    }))
    .expect("start server");

    let clock = fixed_clock();
    let gate = Gate::new(
        Arc::clone(&clock),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter = CallMeter::new();
    let kind = build_kind(Some(&server.base_url), gate, meter).expect("build kind");
    let (decl, sec) = declared_for(PHONE_A, "A");
    let connector = kind
        .open("acme", "whatsapp", &decl, &sec)
        .expect("open connector");

    let make_ctx = |wa_id: &str| {
        let mut reg = BTreeMap::new();
        reg.insert("phone_number_id".to_owned(), PHONE_A.to_owned());
        let canonical = instrukt_connector::canonical_registration("whatsapp", &reg);
        let env = instrukt_connector::ReplyReferenceEnvelope {
            version: instrukt_connector::REPLY_REFERENCE_VERSION,
            registration: canonical.clone(),
            conversation: wa_id.to_owned(),
            activity_at: "2026-12-21T12:00:00Z".parse().expect("ts"),
            destination: serde_json::to_string(&json!({
                "wa_id": wa_id,
                "phone_number_id": PHONE_A
            }))
            .expect("dest"),
        };
        (canonical, serde_json::to_string(&env).expect("env"))
    };

    let (reg, expired_ref) = make_ctx("31644440001");
    let expired_err = connector
        .answer(
            "31644440001",
            "Late reply after 24 hours",
            None,
            RequestContext::new(Some(&reg), Some(&expired_ref)),
        )
        .await
        .expect_err("131047 must return AnswerError");
    assert_eq!(
        expired_err.disposition,
        AnswerDisposition::ReplyWindowExpired
    );
    assert!(expired_err.disposition.allows_email_fallback());
    assert!(!expired_err.to_string().contains(TOKEN_A));

    let (reg, other_ref) = make_ctx("31644440002");
    let other_err = connector
        .answer(
            "31644440002",
            "Other API error",
            None,
            RequestContext::new(Some(&reg), Some(&other_ref)),
        )
        .await
        .expect_err("code 100 must return AnswerError");
    assert_eq!(other_err.disposition, AnswerDisposition::Other);
    assert!(!other_err.disposition.allows_email_fallback());
}

#[tokio::test]
async fn permissions_typing_markdown_capture_and_unsupported_workspace_ops() {
    let server = FakeMetaServer::start(Arc::new(|req| {
        if req.method == "GET"
            && req.url == format!("/v22.0/{PHONE_A}?fields=id%2Cdisplay_phone_number")
        {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                serde_json::to_vec(&json!({
                    "id": PHONE_A,
                    "display_phone_number": "+1 555-000-1111"
                }))
                .expect("json"),
            );
        }
        if req.method == "POST" && req.url == format!("/v22.0/{PHONE_A}/messages") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                serde_json::to_vec(&json!({ "success": true })).expect("json"),
            );
        }
        (404, vec![], b"{}".to_vec())
    }))
    .expect("start server");

    let clock = fixed_clock();
    let gate = Gate::new(
        Arc::clone(&clock),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter = CallMeter::new();
    let kind = build_kind(Some(&server.base_url), gate, meter).expect("build kind");
    let (decl, sec) = declared_for(PHONE_A, "A");
    let connector = kind
        .open("acme", "whatsapp", &decl, &sec)
        .expect("open connector");

    // Permission check verifies phone_number_id with Meta.
    assert_eq!(
        connector
            .check_permissions()
            .await
            .expect("check_permissions"),
        PermissionCheck::Ready
    );
    assert_eq!(server.count(), 1);

    // Unsupported workspace operations refuse with ZERO Meta calls.
    assert!(connector.list_members().await.is_err());
    assert!(connector.list_channels().await.is_err());
    assert!(
        connector
            .resolve_target(
                &TargetSpec::Channel("general".into()),
                instrukt_connector::RequestContext::default(),
            )
            .await
            .is_err()
    );
    assert!(
        connector
            .direct_message("31612345678", "hi", RequestContext::default())
            .await
            .is_err()
    );
    assert!(!connector.supports_scheduled_messages());
    assert!(
        connector
            .schedule_message(
                "31612345678",
                "later",
                "2026-12-22T12:00:00Z".parse().expect("ts")
            )
            .await
            .is_err()
    );
    assert!(connector.list_scheduled_messages(None).await.is_err());
    assert!(
        connector
            .cancel_scheduled_message("id", None)
            .await
            .is_err()
    );
    assert!(
        connector
            .react(
                &MessageAddress {
                    conversation: "31612345678".into(),
                    message: "id".into(),
                },
                None,
                RequestContext::default(),
            )
            .await
            .is_err()
    );

    // Capture yields empty earlier range with zero Meta calls.
    struct RecordingSelector(Option<usize>);
    impl ContextSelector for RecordingSelector {
        fn set_limit(&mut self, limit: usize) {
            self.0 = Some(limit);
        }
        fn consider(&mut self, _fact: &EarlierFact<'_>) -> ContextDecision {
            ContextDecision::Stop
        }
    }
    let mut sel = RecordingSelector(None);
    let captured = connector
        .capture(
            "31612345678",
            "wamid.1",
            "hi",
            RequestContext::default(),
            &mut sel,
        )
        .await
        .expect("capture");
    assert_eq!(sel.0, Some(0));
    assert!(captured.selected_newest_first.is_empty());
    assert_eq!(
        server.count(),
        1,
        "unsupported ops and capture must make zero calls"
    );

    // Typing indicator sends status=read + typing_indicator when Some, no-op on None.
    let mut reg = BTreeMap::new();
    reg.insert("phone_number_id".to_owned(), PHONE_A.to_owned());
    let canonical = instrukt_connector::canonical_registration("whatsapp", &reg);
    let env = instrukt_connector::ReplyReferenceEnvelope {
        version: instrukt_connector::REPLY_REFERENCE_VERSION,
        registration: canonical.clone(),
        conversation: "31612345678".to_owned(),
        activity_at: "2026-12-21T12:00:00Z".parse().expect("ts"),
        destination: serde_json::to_string(&json!({
            "wa_id": "31612345678",
            "phone_number_id": PHONE_A
        }))
        .expect("dest"),
    };
    let ref_json = serde_json::to_string(&env).expect("env");
    let ctx = RequestContext::new(Some(&canonical), Some(&ref_json));
    let place = connector.place("31612345678", "wamid.incoming1");
    connector
        .status(&place, Some("working"), ctx)
        .await
        .expect("typing indicator");
    assert_eq!(server.count(), 2);
    connector
        .status(&place, None, ctx)
        .await
        .expect("clear no-op");
    assert_eq!(server.count(), 2, "clearing typing indicator is a no-op");

    let reqs = server.recorded();
    assert_eq!(reqs[1]["body"]["status"], "read");
    assert_eq!(reqs[1]["body"]["message_id"], "wamid.incoming1");
    assert_eq!(reqs[1]["body"]["typing_indicator"]["type"], "text");

    // Markdown formatting checks (bold, italic, strikethrough, code, link, HTML stripped).
    let formatted = format_markdown_for_whatsapp(
        "# Summary\n\nUse **bold**, *italic*, ~~old~~, `code`, [Docs](https://example.com) and <b>raw</b>.",
    );
    assert!(formatted.contains("*Summary*"));
    assert!(formatted.contains("*bold*"));
    assert!(formatted.contains("_italic_"));
    assert!(formatted.contains("~old~"));
    assert!(formatted.contains("`code`"));
    assert!(formatted.contains("Docs (https://example.com)"));
    assert!(!formatted.contains("<b>"));

    // Non-loopback INSTRUKT_WHATSAPP_API_URL is refused.
    let clock2 = fixed_clock();
    let gate2 = Gate::new(
        Arc::clone(&clock2),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter2 = CallMeter::new();
    assert!(
        WhatsAppKind::build(
            &|k| (k == API_URL_SETTING).then(|| "https://evil.example.com".to_owned()),
            gate2,
            meter2,
            "test",
            CallMode::OneShot
        )
        .is_err()
    );
    assert_eq!(WHATSAPP_DECLARATION.key, "whatsapp");
}
