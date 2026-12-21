//! Spec-bound integration tests for `project/instrukt/spec/feature/company/embedded-chat`
//! (`UC-EMC1`–`UC-EMC7`): single-script Shadow DOM widget + static safety,
//! config & port-collision validation, visitor sessions & idempotent intake,
//! live SSE streaming + keepalive + reconnect catch-up + allow-listed jailed
//! activity projection, GFM AST rendering & image-origin policy, SafeLinks-safe
//! email-verification landing handoff, late-reply SMTP delivery over loopback
//! TLS, and fail-closed origin/admission enforcement.

use std::collections::BTreeSet;
use std::error::Error;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use instrukt_company::conversations::Ports;
use instrukt_company::website_chat::{
    BlockNode, ChatAuthor, HttpState, RenderPolicy, ReplyDeliveryContext, ReplyDeliveryOutcome,
    SseFrame, VerificationLookupError, VerifiedConversation, VerifyRefused, VisitorVerification,
    WEBSITE_DECLARATION, WIDGET_JS, WebsiteChatHub, WebsiteKind, WidgetActivity, WireMessage,
    bind_loopback, connect_activity_consumer, deliver_persisted_reply, project_activity,
    prune_idle_conversations, render_markdown, revoke_connector_conversations, serve,
};
use instrukt_company::{KindBuildContext, website_chat};
use instrukt_connector::{
    Admission, CallMode, ConnectorError, Declared, IdentifierFormat, Inbox, Incoming, Kind,
    RequestContext, SecretResolver,
};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, CONFIG_FILE_NAME, GLOBAL_SCHEMA_VERSION,
    PROJECT_SCHEMA_VERSION, SecretSource, install_connector_declarations, set_secret_in,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::StateRead;
use instrukt_outside::{CallMeter, Gate, Report};
use instrukt_runner::events::{EventCatalog, WebsiteChatReplyPosted, WebsiteChatVisitorVerified};
use instrukt_runner::interfaces::CompanyPorts;
use instrukt_runner::jailed::ActivityEvent;
use jiff::{SignedDuration, Timestamp};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use reqwest::StatusCode;
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct RecordingInbox {
    retained: Mutex<Vec<Incoming>>,
    connected: AtomicUsize,
}

impl RecordingInbox {
    fn new() -> Self {
        Self {
            retained: Mutex::new(Vec::new()),
            connected: AtomicUsize::new(0),
        }
    }

    fn snapshot(&self) -> Vec<Incoming> {
        self.retained
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Inbox for RecordingInbox {
    fn retain(&self, incoming: Incoming) -> Result<(), ConnectorError> {
        self.retained
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(incoming);
        Ok(())
    }

    fn connected(&self) {
        self.connected.fetch_add(1, Ordering::SeqCst);
    }

    fn unretained(&self, _cause: &str) {}
}

struct NoSecrets;
impl SecretResolver for NoSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        Err(ConnectorError::new(format!(
            "unexpected secret resolution: {reference}"
        )))
    }
}

struct MockVerifier {
    verify_calls: AtomicUsize,
    expected_token: String,
    conversation_id: String,
    email: Mutex<Option<String>>,
}

#[async_trait]
impl VisitorVerification for MockVerifier {
    async fn verify(
        &self,
        _company: &str,
        _connector: &str,
        link_token: &str,
    ) -> Result<VerifiedConversation, VerifyRefused> {
        self.verify_calls.fetch_add(1, Ordering::SeqCst);
        if link_token == self.expected_token {
            Ok(VerifiedConversation {
                conversation: self.conversation_id.clone(),
            })
        } else {
            Err(VerifyRefused::InvalidOrExpired)
        }
    }

    async fn verified_email(
        &self,
        _company: &str,
        _connector: &str,
        conversation: &str,
    ) -> Result<Option<String>, VerificationLookupError> {
        if conversation == self.conversation_id {
            Ok(self
                .email
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone())
        } else {
            Ok(None)
        }
    }
}

fn init_git_repo(dir: &Path) -> TestResult {
    let run = |args: &[&str]| -> TestResult {
        let out = Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgSign=false"])
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.test")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.test")
            .output()?;
        if !out.status.success() {
            return Err(format!(
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        Ok(())
    };
    run(&["init", "-b", "main", "-q"])?;
    run(&["add", "-A"])?;
    run(&["commit", "-q", "-m", "initial"])?;
    Ok(())
}

fn setup_company_home(
    home: &Home,
    company: &str,
    company_yaml: &str,
    global_yaml: &str,
) -> TestResult {
    if let Some(parent) = home.global_config().parent() {
        fsx::create_dir_all(parent)?;
    }
    fsx::write(home.global_config(), global_yaml)?;
    let slug = ProjectSlug::parse(company)?;
    let dir = home.company_dir(&slug);
    fsx::create_dir_all(&dir)?;
    fsx::write(dir.join(COMPANY_DOCUMENT), company_yaml)?;
    fsx::write(
        dir.join(CONFIG_FILE_NAME),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-{company}\ncompany_repository: true\ncompany_name: Acme Corp\nmodules:\n  todos: false\n"
        ),
    )?;
    init_git_repo(&dir)?;
    Ok(())
}

struct TestServerOpts<'a> {
    home: Home,
    company: &'a str,
    connector: &'a str,
    allowed_origins: &'a [&'a str],
    connector_origin: Option<&'a str>,
    hub: Arc<WebsiteChatHub>,
    verification: Option<Arc<dyn VisitorVerification>>,
    inbox: Arc<RecordingInbox>,
    keepalive_interval: Duration,
}

async fn start_test_server(
    opts: TestServerOpts<'_>,
) -> TestResult<(u16, watch::Sender<bool>, tokio::task::JoinHandle<()>)> {
    let listener = bind_loopback(0).await?;
    let port = listener.local_addr()?.port();
    let origins: BTreeSet<String> = opts
        .allowed_origins
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let policy = RenderPolicy::new(origins.iter().cloned(), opts.connector_origin);
    let now: Timestamp = "2026-12-21T12:00:00Z".parse()?;
    let (widget_js, widget_etag) = HttpState::render_widget_bundle(&policy);
    let state = Arc::new(HttpState {
        home: opts.home,
        company: ProjectSlug::parse(opts.company)?,
        connector: opts.connector.to_owned(),
        prefix: format!("/chat/{}", opts.connector),
        allowed_origins: origins,
        render_policy: policy,
        hub: opts.hub,
        verification: opts.verification,
        inbox: opts.inbox,
        clock: Arc::new(move || now),
        keepalive_interval: opts.keepalive_interval,
        widget_js,
        widget_etag,
    });
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = tokio::spawn(async move {
        serve(listener, state, shutdown_rx).await;
    });
    Ok((port, shutdown_tx, handle))
}

// spec: project/instrukt/spec/feature/company/embedded-chat UC-EMC1
#[tokio::test]
async fn uc_emc1_widget_script_shadow_dom_profiles_static_safety_and_config_validation()
-> TestResult {
    static TEST_DECLS: [&instrukt_connector::Declaration; 1] = [&WEBSITE_DECLARATION];
    install_connector_declarations(&TEST_DECLS);

    // 1. Static security invariant: zero unsafe DOM/code sinks in widget.js.
    for forbidden in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "eval(",
        "Function(",
        "document.write",
    ] {
        assert!(
            !WIDGET_JS.contains(forbidden),
            "widget.js must never contain unsafe sink `{forbidden}`"
        );
    }

    // 2. Verify Shadow DOM, composable shape/color profiles, CSS variables,
    // host font inheritance, light/dark detection, and automatic accent contrast.
    assert!(WIDGET_JS.contains("attachShadow({ mode: \"open\" })"));
    assert!(WIDGET_JS.contains("customElements.define(\"instrukt-chat\""));
    for shape in ["soft:", "sharp:", "round:"] {
        assert!(WIDGET_JS.contains(shape), "missing shape profile {shape}");
    }
    for color in ["neutral:", "instrukt:", "warm:", "ocean:"] {
        assert!(WIDGET_JS.contains(color), "missing color profile {color}");
    }
    for token in [
        "--instrukt-chat-accent",
        "--instrukt-chat-on-accent",
        "--instrukt-chat-radius",
        "--instrukt-chat-line",
        "--instrukt-chat-font",
        "oklch(from var(--instrukt-chat-accent)",
        "MutationObserver",
        "prefers-color-scheme: dark",
        "referrerPolicy = \"no-referrer\"",
        "all: initial;",
        "letter-spacing: normal;",
    ] {
        assert!(
            WIDGET_JS.contains(token),
            "widget.js missing token `{token}`"
        );
    }

    // 3. Verify GET /chat/website/widget.js serves script with ETag & explicit Cache-Control.
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().to_path_buf());
    let hub = Arc::new(WebsiteChatHub::default());
    let inbox = Arc::new(RecordingInbox::new());
    let (port, shutdown, handle) = start_test_server(TestServerOpts {
        home: home.clone(),
        company: "acme",
        connector: "website",
        allowed_origins: &["https://example.com", "https://www.example.com"],
        connector_origin: Some("https://in-acme.instrukt.ai"),
        hub,
        verification: None,
        inbox,
        keepalive_interval: Duration::from_secs(15),
    })
    .await?;

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{port}/chat/website/widget.js"))
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/javascript; charset=utf-8")
    );
    assert!(
        resp.headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|cc| cc.contains("max-age="))
    );
    // Shared-cache safety: Vary: Origin must always be emitted on widget.js
    // (absent Origin, unlisted Origin, listed Origin, and 304 Not Modified),
    // while Access-Control-Allow-Origin is only emitted for listed origins.
    assert_eq!(
        resp.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin")
    );
    assert!(resp.headers().get("access-control-allow-origin").is_none());
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_owned();
    let served_js = resp.text().await?;
    // Verify server injects all declared allowed_origins + connector origin
    // for inline image checking (including sibling origins like apex + www).
    assert!(served_js.contains(
        "var ALLOWED_IMAGE_ORIGINS = [\"https://example.com\",\"https://in-acme.instrukt.ai\",\"https://www.example.com\"];"
    ));
    // Verify served script never persists lastEventId into localStorage so page
    // reload always sends Last-Event-ID: 0 and restores full conversation history.
    assert!(!served_js.contains(".lastEventId"));
    assert!(!served_js.contains("lastEventId:"));
    assert!(served_js.contains("this._lastEventId = 0;"));
    // Verify ETag changes when allowed_origins change.
    let (_, other_etag) = HttpState::render_widget_bundle(&RenderPolicy::new(
        ["https://example.com".to_owned()],
        None,
    ));
    assert_ne!(etag, other_etag);

    let unlisted_js = client
        .get(format!("http://127.0.0.1:{port}/chat/website/widget.js"))
        .header("Origin", "https://unlisted.example")
        .send()
        .await?;
    assert_eq!(unlisted_js.status(), StatusCode::OK);
    assert_eq!(
        unlisted_js
            .headers()
            .get("vary")
            .and_then(|v| v.to_str().ok()),
        Some("Origin")
    );
    assert!(
        unlisted_js
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );

    let listed_js = client
        .get(format!("http://127.0.0.1:{port}/chat/website/widget.js"))
        .header("Origin", "https://example.com")
        .send()
        .await?;
    assert_eq!(listed_js.status(), StatusCode::OK);
    assert_eq!(
        listed_js
            .headers()
            .get("vary")
            .and_then(|v| v.to_str().ok()),
        Some("Origin")
    );
    assert_eq!(
        listed_js
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://example.com")
    );

    let not_modified = client
        .get(format!("http://127.0.0.1:{port}/chat/website/widget.js"))
        .header("If-None-Match", &etag)
        .send()
        .await?;
    assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        not_modified
            .headers()
            .get("vary")
            .and_then(|v| v.to_str().ok()),
        Some("Origin")
    );

    // 4. Verify SiteOrigin syntax rules and port-collision validation.
    assert!(IdentifierFormat::SiteOrigin.is_valid("https://example.com"));
    assert!(IdentifierFormat::SiteOrigin.is_valid("https://docs.example.co.uk"));
    for bad in [
        "http://example.com",
        "https://example.com/",
        "https://example.com:8443",
        "https://example.com/path",
        "https://EXAMPLE.com",
        "https://127.0.0.1",
        "https://localhost",
        "null",
    ] {
        assert!(
            !IdentifierFormat::SiteOrigin.is_valid(bad),
            "SiteOrigin must reject `{bad}`"
        );
    }

    let global_yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: box-1\n  port: 8788\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n"
    );
    let colliding_company = format!(
        "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nconnectors:\n  website:\n    handle: '@help'\n    allowed_origins:\n      - https://example.com\n    listen_port: 8788\n"
    );
    setup_company_home(&home, "acme", &colliding_company, &global_yaml)?;
    let findings = instrukt_core::config::validate(
        &home,
        &instrukt_core::config::Layer::company(ProjectSlug::parse("acme")?),
    )?;
    assert!(
        findings.iter().any(
            |f| f.key == "connectors.website.listen_port" && f.message.contains("ingress.port")
        ),
        "expected ingress.port collision finding, got: {findings:?}"
    );

    // Collision against global `nats.local.url` port must also be rejected.
    let nats_colliding = format!(
        "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nconnectors:\n  website:\n    handle: '@help'\n    allowed_origins:\n      - https://example.com\n    listen_port: 4222\n"
    );
    fsx::write(
        home.company_dir(&ProjectSlug::parse("acme")?)
            .join(COMPANY_DOCUMENT),
        &nats_colliding,
    )?;
    let nats_findings = instrukt_core::config::validate(
        &home,
        &instrukt_core::config::Layer::company(ProjectSlug::parse("acme")?),
    )?;
    assert!(
        nats_findings
            .iter()
            .any(|f| f.key == "connectors.website.listen_port"
                && f.message.contains("nats.local.url")),
        "expected nats.local.url collision finding, got: {nats_findings:?}"
    );

    let _ = shutdown.send(true);
    let _ = handle.await;
    Ok(())
}

// spec: project/instrukt/spec/feature/company/embedded-chat UC-EMC2
#[tokio::test]
async fn uc_emc2_lazy_session_idempotent_intake_history_restore_and_auth_isolation() -> TestResult {
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().to_path_buf());
    let hub = Arc::new(WebsiteChatHub::default());
    let inbox = Arc::new(RecordingInbox::new());
    let (port, shutdown, handle) = start_test_server(TestServerOpts {
        home: home.clone(),
        company: "acme",
        connector: "website",
        allowed_origins: &["https://example.com", "https://other.example.com"],
        connector_origin: None,
        hub: Arc::clone(&hub),
        verification: None,
        inbox: Arc::clone(&inbox),
        keepalive_interval: Duration::from_secs(15),
    })
    .await?;

    let client = reqwest::Client::new();
    let msg_url = format!("http://127.0.0.1:{port}/chat/website/messages");

    // First message lazily creates session and returns opaque bearer token.
    let r1 = client
        .post(&msg_url)
        .header("Origin", "https://example.com")
        .json(&serde_json::json!({ "client_id": "msg-1", "text": "Hello from visitor" }))
        .send()
        .await?;
    assert_eq!(r1.status(), StatusCode::CREATED);
    let body1: serde_json::Value = r1.json().await?;
    let conv_id = body1["conversation_id"].as_str().unwrap().to_owned();
    let token = body1["bearer_token"].as_str().unwrap().to_owned();
    assert_eq!(conv_id.len(), 32);
    assert_eq!(token.len(), 64);

    // Bearer token must never enter Incoming or raw SQLite columns.
    let retained = inbox.snapshot();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].conversation, conv_id);
    assert!(!retained[0].sender.contains(&token));
    assert!(!retained[0].text.contains(&token));

    // Retrying with the exact same client_id is idempotent and does not duplicate inbox retain.
    let dup = client
        .post(&msg_url)
        .header("Origin", "https://example.com")
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({ "client_id": "msg-1", "text": "Hello from visitor" }))
        .send()
        .await?;
    assert_eq!(dup.status(), StatusCode::OK);
    let dup_body: serde_json::Value = dup.json().await?;
    assert_eq!(dup_body["message"]["seq"], body1["message"]["seq"]);
    assert_eq!(inbox.snapshot().len(), 1);

    // Wrong token, cross-origin token replay, and query-string ?token= must all be refused.
    let wrong_tok = client
        .get(format!("http://127.0.0.1:{port}/chat/website/stream"))
        .header("Origin", "https://example.com")
        .header("Authorization", format!("Bearer {}", "a".repeat(64)))
        .send()
        .await?;
    assert_eq!(wrong_tok.status(), StatusCode::UNAUTHORIZED);

    let wrong_origin = client
        .get(format!("http://127.0.0.1:{port}/chat/website/stream"))
        .header("Origin", "https://other.example.com")
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await?;
    assert_eq!(wrong_origin.status(), StatusCode::UNAUTHORIZED);

    let query_tok = client
        .get(format!(
            "http://127.0.0.1:{port}/chat/website/stream?token={token}"
        ))
        .header("Origin", "https://example.com")
        .send()
        .await?;
    assert_eq!(query_tok.status(), StatusCode::BAD_REQUEST);

    // Restoring history via Last-Event-ID: 0 returns prior conversation messages.
    let mut stream_resp = client
        .get(format!("http://127.0.0.1:{port}/chat/website/stream"))
        .header("Origin", "https://example.com")
        .header("Authorization", format!("Bearer {token}"))
        .header("Last-Event-ID", "0")
        .send()
        .await?;
    assert_eq!(stream_resp.status(), StatusCode::OK);
    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && !collected.contains("Hello from visitor") {
        if let Ok(Some(chunk)) =
            tokio::time::timeout(Duration::from_millis(500), stream_resp.chunk()).await?
        {
            collected.push_str(&String::from_utf8_lossy(&chunk));
        }
    }
    assert!(collected.contains("event: message"));
    assert!(collected.contains("Hello from visitor"));

    // Idle retention pruning removes aged conversations cleanly from state/helpdesk.db
    // (never creating website_chat tables in state/instrukt.db).
    assert!(
        home.helpdesk_db_file().exists(),
        "website chat sessions must live in state/helpdesk.db per ADR-0013"
    );
    assert!(
        !home.state_db_file().exists(),
        "visitor intake must not touch state/instrukt.db or state/writer.lock"
    );
    let future = "2027-03-01T00:00:00Z".parse::<Timestamp>()?;
    let pruned = prune_idle_conversations(&home, future)?;
    assert_eq!(pruned, 1);

    // GDPR erasure via JailedRuntime::erase_by_email atomically removes a
    // linked website-chat conversation and its transcript from state/helpdesk.db
    // with zero residual personal bytes in DB or WAL pages.
    let sentinel = "SECRET_GDPR_VISITOR_TRANSCRIPT_987654321";
    let (gdpr_session, _) = website_chat::_store::create_session_with_message(
        &home,
        "acme",
        "website",
        "https://example.com",
        "gdpr-m1",
        sentinel,
        "2026-12-21T12:00:00Z".parse()?,
    )?;
    let helpdesk = instrukt_runner::jailed::HelpdeskStore::new(&home);
    helpdesk.write(|tx| {
        tx.execute(
            "INSERT INTO helpdesk_conversations
                 (id, company, procedure_id, principal_kind, principal_id, verified_email, status, created_at, updated_at)
             VALUES (?1, 'acme', 'project/company-acme/procedure/help-desk', 'visitor', ?1, 'visitor@example.test', 'active', '2026-12-21T12:00:00Z', '2026-12-21T12:00:00Z')",
            instrukt_core::state_db::rusqlite::params![gdpr_session.conversation.id],
        )
        .map_err(instrukt_runner::state::sql(&home.helpdesk_db_file()))?;
        Ok(())
    })?;
    let runtime = instrukt_runner::jailed::JailedRuntime::new(
        home.clone(),
        instrukt_core::config::Env::default(),
    );
    let erase_report =
        runtime.erase_by_email(&ProjectSlug::parse("acme")?, "visitor@example.test")?;
    assert_eq!(erase_report.conversations_deleted, 1);
    assert!(erase_report.vacuumed);
    assert!(
        website_chat::_store::authenticate_token(
            &home,
            "acme",
            "website",
            &gdpr_session.bearer_token
        )?
        .is_none(),
        "erased website chat conversation must be deleted atomically"
    );
    let mut db_bytes = std::fs::read(home.helpdesk_db_file())?;
    let wal_path = home.helpdesk_db_file().with_extension("db-wal");
    if wal_path.exists() {
        db_bytes.extend(std::fs::read(&wal_path)?);
    }
    assert!(
        !db_bytes
            .windows(sentinel.len())
            .any(|w| w == sentinel.as_bytes()),
        "erased website chat transcript bytes must not linger in state/helpdesk.db or WAL"
    );

    let _ = shutdown.send(true);
    let _ = handle.await;
    Ok(())
}

// spec: project/instrukt/spec/feature/company/embedded-chat UC-EMC3
#[tokio::test]
async fn uc_emc3_live_sse_keepalive_reconnect_catchup_and_allowlisted_activity() -> TestResult {
    // 1. Verify allow-listed activity projection strips internal thoughts, provider/model,
    // TextDelta, Completed.reply_text, and Failed.summary.
    let working_ev = ActivityEvent::Working {
        conversation_id: "abc".into(),
        turn_id: "t1".into(),
        attempt: 1,
        provider: "secret-provider".into(),
        model: "secret-model".into(),
        timestamp: "2026-12-21T12:00:00Z".into(),
    };
    let (cid1, a1) = project_activity(&working_ev);
    assert_eq!(cid1, "abc");
    assert_eq!(
        a1,
        WidgetActivity::Working {
            turn_id: "t1".into(),
            timestamp: "2026-12-21T12:00:00Z".into(),
        }
    );
    let (_, a_delta) = project_activity(&ActivityEvent::TextDelta {
        conversation_id: "abc".into(),
        turn_id: "t1".into(),
        attempt: 1,
        delta: "partial internal draft".into(),
    });
    assert!(matches!(a_delta, WidgetActivity::Working { .. }));

    let (_, a_tool) = project_activity(&ActivityEvent::ToolCompleted {
        conversation_id: "abc".into(),
        turn_id: "t1".into(),
        attempt: 1,
        step_id: 7,
        tool_kind: "docs".into(),
        tool_target: "pricing.md".into(),
        decision: "allowed".into(),
        outcome: "succeeded".into(),
        output_preview: "Starter plan is €49/mo".into(),
        timestamp: "2026-12-21T12:00:02Z".into(),
    });
    assert!(matches!(
        a_tool,
        WidgetActivity::ToolCompleted {
            step_id: 7,
            ref output_preview,
            ..
        } if output_preview == "Starter plan is €49/mo"
    ));

    let (_, a_done) = project_activity(&ActivityEvent::Completed {
        conversation_id: "abc".into(),
        turn_id: "t1".into(),
        attempt: 1,
        provider: "secret".into(),
        model: "secret".into(),
        reply_text: "DO NOT DOUBLE DELIVER".into(),
        timestamp: "2026-12-21T12:00:05Z".into(),
    });
    assert!(matches!(a_done, WidgetActivity::Idle { .. }));

    let (_, a_fail) = project_activity(&ActivityEvent::Failed {
        conversation_id: "abc".into(),
        turn_id: "t1".into(),
        summary: "internal API key expired".into(),
        timestamp: "2026-12-21T12:00:05Z".into(),
    });
    let serialized_fail = serde_json::to_string(&a_fail)?;
    assert!(!serialized_fail.contains("API key"));

    // Activity SSE frame must NEVER emit `id:` so Last-Event-ID is unaffected.
    let encoded_act = SseFrame::Activity(a1.clone()).encode_sse()?;
    assert!(!encoded_act.contains("id:"));
    assert!(encoded_act.starts_with("event: activity\ndata:"));

    // 2. Live HTTP SSE stream headers, fast keepalive heartbeat, answer() + reply_posted event,
    // live delivery, and Last-Event-ID reconnect catch-up.
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().to_path_buf());
    let hub = Arc::new(WebsiteChatHub::default());
    let inbox = Arc::new(RecordingInbox::new());
    let (port, shutdown, handle) = start_test_server(TestServerOpts {
        home: home.clone(),
        company: "acme",
        connector: "website",
        allowed_origins: &["https://example.com"],
        connector_origin: None,
        hub: Arc::clone(&hub),
        verification: None,
        inbox: Arc::clone(&inbox),
        keepalive_interval: Duration::from_millis(80),
    })
    .await?;

    let client = reqwest::Client::new();
    let r1 = client
        .post(format!("http://127.0.0.1:{port}/chat/website/messages"))
        .header("Origin", "https://example.com")
        .json(&serde_json::json!({ "client_id": "m1", "text": "What are your hours?" }))
        .send()
        .await?;
    let body1: serde_json::Value = r1.json().await?;
    let conv_id = body1["conversation_id"].as_str().unwrap().to_owned();
    let token = body1["bearer_token"].as_str().unwrap().to_owned();
    let seq1 = body1["message"]["seq"].as_i64().unwrap();

    let mut stream = client
        .get(format!("http://127.0.0.1:{port}/chat/website/stream"))
        .header("Origin", "https://example.com")
        .header("Authorization", format!("Bearer {token}"))
        .header("Last-Event-ID", seq1.to_string())
        .send()
        .await?;
    assert_eq!(stream.status(), StatusCode::OK);
    assert_eq!(
        stream
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("text/event-stream; charset=utf-8")
    );
    assert_eq!(
        stream
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-cache, no-transform")
    );
    assert_eq!(
        stream
            .headers()
            .get("x-accel-buffering")
            .and_then(|v| v.to_str().ok()),
        Some("no")
    );

    // Wait briefly so subscription is active and a keepalive comment arrives.
    tokio::time::sleep(Duration::from_millis(120)).await;
    hub.publish_activity(&conv_id, a_tool);

    // Post agent reply through WebsiteConnector::answer(), verifying event log carries no reply text.
    let now: Timestamp = "2026-12-21T12:01:00Z".parse()?;
    let kind = WebsiteKind::new(home.clone(), Arc::clone(&hub), None, Arc::new(move || now));
    let mut declared = Declared::default();
    declared.insert_set("allowed_origins", vec!["https://example.com".into()]);
    declared.insert_count("listen_port", 19001);
    let connector = kind.open("acme", "website", &declared, &NoSecrets)?;
    let receipt = connector
        .answer(
            &conv_id,
            "We are open **Monday to Friday**.",
            None,
            RequestContext::default(),
        )
        .await?;
    let seq2: i64 = receipt
        .message_id
        .as_deref()
        .and_then(|id| id.strip_prefix("m:"))
        .unwrap()
        .parse()?;

    // Confirm company.website_chat.reply_posted is in events table WITHOUT reply body.
    let db = StateRead::open(&home)?.unwrap();
    let payload: String = db.conn().query_row(
        "SELECT payload FROM events WHERE name = ?1 ORDER BY seq DESC LIMIT 1",
        [WebsiteChatReplyPosted::EVENT_TYPE],
        |row| row.get(0),
    )?;
    assert!(!payload.contains("Monday to Friday"));
    assert!(payload.contains(&conv_id));

    // Verify Ports::deliver_website_chat_reply refuses delivery (does not silently ACK
    // with an empty hub) when connector hosting has not been started in this process.
    let unhosted_ports = Ports::new(Vec::new(), CallMeter::default());
    let unhosted_err = unhosted_ports
        .deliver_website_chat_reply(
            &home,
            &ProjectSlug::parse("acme")?,
            "website",
            &conv_id,
            seq2,
            now,
        )
        .expect_err("unhosted process must refuse reply_posted delivery");
    assert!(
        unhosted_err.0.contains("not active"),
        "expected inactive-host error, got: {unhosted_err:?}"
    );

    // Deliver reply via retained-consumer helper -> pushes live over SSE.
    let meter = CallMeter::default();
    let outcome = deliver_persisted_reply(ReplyDeliveryContext {
        home: &home,
        hub: &hub,
        verification: None,
        meter: &meter,
        company: &ProjectSlug::parse("acme")?,
        connector: "website",
        conversation: &conv_id,
        seq: seq2,
        now,
        extra_root_ca_der: None,
    })
    .await?;
    assert_eq!(outcome, ReplyDeliveryOutcome::PushedLive(1));

    let mut received = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline
        && (!received.contains(": ka")
            || !received.contains("event: activity")
            || !received.contains("Monday to Friday"))
    {
        if let Ok(Some(chunk)) =
            tokio::time::timeout(Duration::from_millis(500), stream.chunk()).await?
        {
            received.push_str(&String::from_utf8_lossy(&chunk));
        }
    }
    assert!(
        received.contains(": ka"),
        "expected keepalive comment: {received}"
    );
    assert!(received.contains("event: activity"));
    assert!(received.contains("pricing.md"));
    assert!(received.contains(&format!("id: {seq2}")));
    assert!(received.contains("Monday to Friday"));

    // Disconnect and reconnect with Last-Event-ID = seq1 -> catches up seq2 without repeating seq1.
    drop(stream);
    let mut reconnected = client
        .get(format!("http://127.0.0.1:{port}/chat/website/stream"))
        .header("Origin", "https://example.com")
        .header("Authorization", format!("Bearer {token}"))
        .header("Last-Event-ID", seq1.to_string())
        .send()
        .await?;
    let mut catchup = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && !catchup.contains("Monday to Friday") {
        if let Ok(Some(chunk)) =
            tokio::time::timeout(Duration::from_millis(500), reconnected.chunk()).await?
        {
            catchup.push_str(&String::from_utf8_lossy(&chunk));
        }
    }
    assert!(catchup.contains("Monday to Friday"));
    assert!(!catchup.contains("What are your hours?"));

    // Verify connect_activity_consumer authenticates via EventTransport (nkey seed)
    // and fails closed when local NATS nkey secret is missing rather than attempting
    // an unauthenticated async_nats::connect.
    if let Some(parent) = home.global_config().parent() {
        fsx::create_dir_all(parent)?;
    }
    fsx::write(
        home.global_config(),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n  seed: '${{INSTRUKT_NATS_SEED}}'\n"
        ),
    )?;
    let Err(err) = connect_activity_consumer(&home).await else {
        return Err("must fail closed when nkey seed secret is absent".into());
    };
    assert!(
        err.contains("INSTRUKT_NATS_SEED") || err.contains("secret"),
        "expected nkey seed auth error from EventTransport, got: {err}"
    );

    let _ = shutdown.send(true);
    let _ = handle.await;
    Ok(())
}

// spec: project/instrukt/spec/feature/company/embedded-chat UC-EMC4
#[test]
fn uc_emc4_rich_gfm_ast_safe_links_allowed_origin_images_and_xss_neutralization() {
    let policy = RenderPolicy::new(
        ["https://acme.example".to_owned()],
        Some("https://in-acme.instrukt.ai"),
    );
    let markdown = concat!(
        "## Support Guide\n\n",
        "| Item | Link |\n| --- | --- |\n| Manual | [PDF](https://docs.vendor.example/manual.pdf) |\n\n",
        "```bash\ncurl https://acme.example/health\n```\n\n",
        "Allowed site image: ![Site](https://acme.example/img/arch.png)\n\n",
        "Connector image: ![Badge](https://in-acme.instrukt.ai/assets/badge.png)\n\n",
        "Third-party tracker: ![Track](https://evil.tracker.example/p.gif?u=1)\n\n",
        "Raw HTML: <script>alert('xss')</script> and <img src=x onerror=alert(1)>\n\n",
        "Unsafe links: [js](javascript:alert(2)) [data](data:text/html,hi) [mail](mailto:hi@acme.example)"
    );
    let ast = render_markdown(markdown, &policy);
    assert!(matches!(ast[0], BlockNode::Heading { level: 2, .. }));
    assert!(matches!(ast[1], BlockNode::Table { .. }));
    assert!(matches!(ast[2], BlockNode::CodeBlock { lang: Some(ref l), .. } if l == "bash"));

    let json = serde_json::to_string(&ast).unwrap();
    // Company-origin and connector-origin images remain inline images.
    assert!(json.contains("\"type\":\"image\",\"src\":\"https://acme.example/img/arch.png\""));
    assert!(
        json.contains(
            "\"type\":\"image\",\"src\":\"https://in-acme.instrukt.ai/assets/badge.png\""
        )
    );
    // Unlisted third-party image degrades strictly to a clickable link, NEVER an image.
    assert!(!json.contains("\"type\":\"image\",\"src\":\"https://evil.tracker.example"));
    assert!(json.contains("\"type\":\"link\",\"href\":\"https://evil.tracker.example/p.gif?u=1\""));
    // Public PDF and mailto links are preserved; javascript: and data: are stripped.
    assert!(json.contains("\"href\":\"https://docs.vendor.example/manual.pdf\""));
    assert!(json.contains("\"href\":\"mailto:hi@acme.example\""));
    assert!(!json.contains("\"href\":\"javascript:"));
    assert!(!json.contains("\"href\":\"data:"));
    // Raw HTML is preserved only as escaped text node content.
    assert!(json.contains("\"type\":\"text\""));
    assert!(json.contains("<script>alert('xss')</script>"));
    // Verify WireMessage includes the rendered AST cleanly.
    let wire = WireMessage {
        seq: 1,
        author: "agent".into(),
        body: markdown.into(),
        ast,
        created_at: "2026-12-21T12:00:00Z".into(),
    };
    assert!(!wire.ast.is_empty());
}

// spec: project/instrukt/spec/feature/company/embedded-chat UC-EMC5
#[tokio::test]
async fn uc_emc5_verify_landing_get_non_consuming_post_handoff_and_fail_closed() -> TestResult {
    let catalog = EventCatalog::builtin()?;
    assert!(catalog.get(WebsiteChatReplyPosted::EVENT_TYPE).is_some());
    assert!(
        catalog
            .get(WebsiteChatVisitorVerified::EVENT_TYPE)
            .is_some()
    );

    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().to_path_buf());
    let hub = Arc::new(WebsiteChatHub::default());
    let inbox = Arc::new(RecordingInbox::new());

    // Part A: Active email-wall verifier contract.
    let (created, _msg) = website_chat::_store::create_session_with_message(
        &home,
        "acme",
        "website",
        "https://example.com",
        "c1",
        "Need help with order",
        "2026-12-21T12:00:00Z".parse()?,
    )?;
    let conv_id = created.conversation.id.clone();
    let bearer = created.bearer_token.clone();

    let verifier = Arc::new(MockVerifier {
        verify_calls: AtomicUsize::new(0),
        expected_token: "tok-valid-123".into(),
        conversation_id: conv_id.clone(),
        email: Mutex::new(Some("visitor@example.test".into())),
    });

    let (port, shutdown, handle) = start_test_server(TestServerOpts {
        home: home.clone(),
        company: "acme",
        connector: "website",
        allowed_origins: &["https://example.com"],
        connector_origin: None,
        hub: Arc::clone(&hub),
        verification: Some(Arc::clone(&verifier) as Arc<dyn VisitorVerification>),
        inbox: Arc::clone(&inbox),
        keepalive_interval: Duration::from_secs(15),
    })
    .await?;

    let client = reqwest::Client::new();

    // Open SSE stream for the visitor's chat panel.
    let mut sse = client
        .get(format!("http://127.0.0.1:{port}/chat/website/stream"))
        .header("Origin", "https://example.com")
        .header("Authorization", format!("Bearer {bearer}"))
        .header("Last-Event-ID", "1")
        .send()
        .await?;
    assert_eq!(sse.status(), StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(50)).await;

    // GET /verify/<token> (like SafeLinks scanner) renders confirm form and NEVER calls verifier.
    let get_resp = client
        .get(format!(
            "http://127.0.0.1:{port}/chat/website/verify/tok-valid-123"
        ))
        .send()
        .await?;
    assert_eq!(get_resp.status(), StatusCode::OK);
    assert_eq!(
        get_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        get_resp
            .headers()
            .get("referrer-policy")
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert!(
        get_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|csp| csp.contains("frame-ancestors 'none'"))
    );
    assert_eq!(verifier.verify_calls.load(Ordering::SeqCst), 0);

    // Invalid token on POST fails closed with 400 and emits no event.
    let bad_post = client
        .post(format!(
            "http://127.0.0.1:{port}/chat/website/verify/tok-wrong"
        ))
        .send()
        .await?;
    assert_eq!(bad_post.status(), StatusCode::BAD_REQUEST);

    // Valid token on POST confirms verification, appends visitor_verified event, and pushes SSE.
    let ok_post = client
        .post(format!(
            "http://127.0.0.1:{port}/chat/website/verify/tok-valid-123"
        ))
        .send()
        .await?;
    assert_eq!(ok_post.status(), StatusCode::OK);
    assert!(ok_post.text().await?.contains("Email verified"));

    let db = StateRead::open(&home)?.unwrap();
    let event_count: i64 = db.conn().query_row(
        "SELECT count(*) FROM events WHERE name = ?1",
        [WebsiteChatVisitorVerified::EVENT_TYPE],
        |row| row.get(0),
    )?;
    assert_eq!(event_count, 1);

    let mut sse_buf = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && !sse_buf.contains("event: verified") {
        if let Ok(Some(chunk)) =
            tokio::time::timeout(Duration::from_millis(500), sse.chunk()).await?
        {
            sse_buf.push_str(&String::from_utf8_lossy(&chunk));
        }
    }
    assert!(sse_buf.contains("event: verified"));

    let _ = shutdown.send(true);
    let _ = handle.await;

    // Part B: Inactive verifier (None) fails closed with 503 and emits nothing.
    let (port2, shutdown2, handle2) = start_test_server(TestServerOpts {
        home: home.clone(),
        company: "acme",
        connector: "website",
        allowed_origins: &["https://example.com"],
        connector_origin: None,
        hub: Arc::new(WebsiteChatHub::default()),
        verification: None,
        inbox: Arc::new(RecordingInbox::new()),
        keepalive_interval: Duration::from_secs(15),
    })
    .await?;
    let inactive = client
        .post(format!(
            "http://127.0.0.1:{port2}/chat/website/verify/tok-valid-123"
        ))
        .send()
        .await?;
    assert_eq!(inactive.status(), StatusCode::SERVICE_UNAVAILABLE);
    let _ = shutdown2.send(true);
    let _ = handle2.await;
    Ok(())
}

// spec: project/instrukt/spec/feature/company/embedded-chat UC-EMC6
#[tokio::test]
async fn uc_emc6_late_reply_email_when_disconnected_and_suppressed_when_connected_or_unverified()
-> TestResult {
    instrukt_outside::http::ensure_crypto_provider();
    static TEST_DECLS: [&instrukt_connector::Declaration; 1] = [&WEBSITE_DECLARATION];
    install_connector_declarations(&TEST_DECLS);

    // Stand up loopback implicit-TLS SMTP sink.
    let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate()?;
    let ca = CertifiedIssuer::self_signed(ca_params, ca_key)?;
    let ca_der = ca.der().to_vec();
    let leaf_params = CertificateParams::new(vec!["localhost".to_owned()])?;
    let leaf_key = KeyPair::generate()?;
    let leaf_cert = leaf_params.signed_by(&leaf_key, &ca)?;
    let server_cfg = Arc::new(
        ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![
                    CertificateDer::from(leaf_cert.der().to_vec()),
                    CertificateDer::from(ca_der.clone()),
                ],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der())),
            )?,
    );
    let smtp_listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let smtp_port = smtp_listener.local_addr()?.port();
    let delivered_emails: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let emails_sink = Arc::clone(&delivered_emails);
    let acceptor = TlsAcceptor::from(server_cfg);
    let smtp_task = tokio::spawn(async move {
        while let Ok((stream, _)) = smtp_listener.accept().await {
            let acceptor = acceptor.clone();
            let sink = Arc::clone(&emails_sink);
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(stream).await else {
                    return;
                };
                let (r, mut w) = tokio::io::split(tls);
                let mut reader = BufReader::new(r);
                let _ = w.write_all(b"220 localhost ESMTP\r\n").await;
                let mut line = String::new();
                let mut in_data = false;
                let mut data_buf = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    if in_data {
                        if line == ".\r\n" || line == ".\n" {
                            in_data = false;
                            sink.lock().unwrap().push(std::mem::take(&mut data_buf));
                            let _ = w.write_all(b"250 OK\r\n").await;
                        } else {
                            data_buf.push_str(&line);
                        }
                    } else {
                        let upper = line.to_ascii_uppercase();
                        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
                            let _ = w
                                .write_all(b"250-localhost\r\n250 AUTH PLAIN LOGIN\r\n")
                                .await;
                        } else if upper.starts_with("AUTH") {
                            let _ = w.write_all(b"235 Authentication successful\r\n").await;
                        } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
                            let _ = w.write_all(b"250 OK\r\n").await;
                        } else if upper.starts_with("DATA") {
                            in_data = true;
                            let _ = w
                                .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                                .await;
                        } else if upper.starts_with("QUIT") {
                            let _ = w.write_all(b"221 Bye\r\n").await;
                            break;
                        } else {
                            let _ = w.write_all(b"250 OK\r\n").await;
                        }
                    }
                    line.clear();
                }
            });
        }
    });

    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().to_path_buf());
    let global_yaml = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n");
    let company_yaml = format!(
        "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nemail:\n  host: localhost\n  port: {smtp_port}\n  tls: implicit\n  username: bot@acme.test\n  password: '${{SMTP_PASS}}'\n  from: 'Acme Help <help@acme.test>'\nconnectors:\n  website:\n    handle: '@help'\n    allowed_origins:\n      - https://example.com\n    listen_port: 19002\n"
    );
    setup_company_home(&home, "acme", &company_yaml, &global_yaml)?;
    set_secret_in(
        &home,
        &SecretSource::Company(ProjectSlug::parse("acme")?),
        "SMTP_PASS",
        "super-secret-pass",
    )?;
    // Confirm company admitted cleanly with email.
    let candidate = Admitted::load(&home)?;
    assert!(
        candidate
            .generation
            .company(&ProjectSlug::parse("acme")?)
            .is_some(),
        "company not admitted; findings: {:?}",
        candidate.findings
    );

    let now: Timestamp = "2026-12-21T12:00:00Z".parse()?;
    let (created, _) = website_chat::_store::create_session_with_message(
        &home,
        "acme",
        "website",
        "https://example.com",
        "m1",
        "Will you email me if I leave?",
        now,
    )?;
    let conv_id = created.conversation.id;
    let reply = website_chat::_store::append_reply_and_event(
        &home,
        &ProjectSlug::parse("acme")?,
        "website",
        &conv_id,
        ChatAuthor::Agent,
        "Yes, here is your late reply!",
        now + SignedDuration::from_secs(60),
    )?;

    let hub = Arc::new(WebsiteChatHub::default());
    let meter = CallMeter::default();
    let verifier = MockVerifier {
        verify_calls: AtomicUsize::new(0),
        expected_token: "unused".into(),
        conversation_id: conv_id.clone(),
        email: Mutex::new(Some("visitor@example.test".into())),
    };

    // Case 1: Active SSE stream connected (even if temporarily backlogged) ->
    // counts as connected, pushes live, and sends ZERO emails.
    let sub = hub.subscribe(&conv_id).unwrap();
    for i in 0..80 {
        hub.publish_activity(
            &conv_id,
            WidgetActivity::Working {
                turn_id: format!("t-{i}"),
                timestamp: now.to_string(),
            },
        );
    }
    let out_live = deliver_persisted_reply(ReplyDeliveryContext {
        home: &home,
        hub: &hub,
        verification: Some(&verifier),
        meter: &meter,
        company: &ProjectSlug::parse("acme")?,
        connector: "website",
        conversation: &conv_id,
        seq: reply.seq,
        now,
        extra_root_ca_der: Some(&ca_der),
    })
    .await?;
    assert_eq!(out_live, ReplyDeliveryOutcome::PushedLive(1));
    assert!(delivered_emails.lock().unwrap().is_empty());
    drop(sub);

    // Case 2: Disconnected + no active verifier -> fails closed, sends ZERO emails.
    let out_no_ver = deliver_persisted_reply(ReplyDeliveryContext {
        home: &home,
        hub: &hub,
        verification: None,
        meter: &meter,
        company: &ProjectSlug::parse("acme")?,
        connector: "website",
        conversation: &conv_id,
        seq: reply.seq,
        now,
        extra_root_ca_der: Some(&ca_der),
    })
    .await?;
    assert_eq!(out_no_ver, ReplyDeliveryOutcome::DeferredToReconnect);
    assert!(delivered_emails.lock().unwrap().is_empty());

    // Case 3: Disconnected + active verifier supplies verified email -> delivers via SMTP!
    let out_mail = deliver_persisted_reply(ReplyDeliveryContext {
        home: &home,
        hub: &hub,
        verification: Some(&verifier),
        meter: &meter,
        company: &ProjectSlug::parse("acme")?,
        connector: "website",
        conversation: &conv_id,
        seq: reply.seq,
        now,
        extra_root_ca_der: Some(&ca_der),
    })
    .await?;
    assert_eq!(out_mail, ReplyDeliveryOutcome::Emailed);
    let sent = delivered_emails.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("Yes, here is your late reply!"));

    smtp_task.abort();
    Ok(())
}

// spec: project/instrukt/spec/feature/company/embedded-chat UC-EMC7
#[tokio::test]
async fn uc_emc7_rejects_unlisted_origins_oversized_bodies_and_fails_closed_on_admission()
-> TestResult {
    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().to_path_buf());
    let hub = Arc::new(WebsiteChatHub::default());
    let inbox = Arc::new(RecordingInbox::new());
    let (port, shutdown, handle) = start_test_server(TestServerOpts {
        home: home.clone(),
        company: "acme",
        connector: "website",
        allowed_origins: &["https://allowed.example"],
        connector_origin: None,
        hub: Arc::clone(&hub),
        verification: None,
        inbox: Arc::clone(&inbox),
        keepalive_interval: Duration::from_secs(15),
    })
    .await?;

    let client = reqwest::Client::new();
    let msg_url = format!("http://127.0.0.1:{port}/chat/website/messages");

    // 1. Unlisted origin, missing origin, and `null` origin are rejected with 403 and zero CORS headers.
    for origin in [Some("https://evil.example"), Some("null"), None] {
        let mut req = client.post(&msg_url).json(&serde_json::json!({
            "client_id": "x1",
            "text": "hello"
        }));
        if let Some(o) = origin {
            req = req.header("Origin", o);
        }
        let resp = req.send().await?;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(resp.headers().get("access-control-allow-origin").is_none());
        assert!(
            resp.headers()
                .get("access-control-allow-credentials")
                .is_none()
        );
    }

    // 2. Listed origin preflight emits exact CORS headers and NEVER Allow-Credentials.
    let preflight = client
        .request(reqwest::Method::OPTIONS, &msg_url)
        .header("Origin", "https://allowed.example")
        .send()
        .await?;
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        preflight
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://allowed.example")
    );
    assert!(
        preflight
            .headers()
            .get("access-control-allow-credentials")
            .is_none()
    );

    // 3. Oversized payload returns 413 Payload Too Large.
    let huge = "x".repeat(32 * 1024);
    let too_big = client
        .post(&msg_url)
        .header("Origin", "https://allowed.example")
        .body(format!("{{\"client_id\":\"big\",\"text\":\"{huge}\"}}"))
        .send()
        .await?;
    assert_eq!(too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // 4. Admission returns NotOwn (zero unjailed agent turns) and turn_away posts a notice.
    let now: Timestamp = "2026-12-21T12:00:00Z".parse()?;
    let env_lookup = |_: &str| None;
    let kind = WebsiteKind::build(KindBuildContext {
        home: Some(&home),
        env: &env_lookup,
        gate: Gate::new(
            Arc::new(move || now),
            Arc::new(std::time::Instant::now),
            Report::to(|_| {}),
        ),
        meter: CallMeter::default(),
        caller: "connector.website",
        mode: CallMode::LongLived,
        clock: Arc::new(move || now),
        website_hub: Some(Arc::clone(&hub)),
        visitor_verification: None,
    })?;
    let mut declared = Declared::default();
    declared.insert_set("allowed_origins", vec!["https://allowed.example".into()]);
    declared.insert_count("listen_port", 19003);
    let connector = kind.open("acme", "website", &declared, &NoSecrets)?;
    assert_eq!(connector.admit("visitor:abc").await, Admission::NotOwn);

    let (created, _) = website_chat::_store::create_session_with_message(
        &home,
        "acme",
        "website",
        "https://allowed.example",
        "m1",
        "hi",
        now,
    )?;
    connector
        .turn_away(
            &created.conversation.id,
            "Help desk is not enabled for public visitors yet.",
            RequestContext::default(),
        )
        .await?;
    let rows = website_chat::_store::messages_after(&home, &created.conversation.id, 0, 10)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].author, ChatAuthor::Notice);

    // 5. Removing the website connector and running `maintain_conversations`
    // revokes all active visitor tokens so they cannot be reused even if a
    // connector with the same key is later restored.
    let global_yaml = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n");
    let with_website = format!(
        "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nconnectors:\n  website:\n    handle: '@help'\n    allowed_origins:\n      - https://allowed.example\n    listen_port: 19003\n"
    );
    setup_company_home(&home, "acme", &with_website, &global_yaml)?;
    let slug = ProjectSlug::parse("acme")?;
    let admitted_before = Admitted::load(&home)?.generation;
    let ports = Ports::new(Vec::new(), CallMeter::default());
    // While declared, maintenance retains the active visitor token.
    ports.maintain_conversations(&home, &admitted_before, now)?;
    assert!(
        website_chat::_store::authenticate_token(&home, "acme", "website", &created.bearer_token)?
            .is_some()
    );
    // Remove `connectors.website` from company.yaml -> maintenance immediately revokes its tokens.
    let without_website = format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n");
    let company_dir = home.company_dir(&slug);
    fsx::write(company_dir.join(COMPANY_DOCUMENT), &without_website)?;
    let out = Command::new("git")
        .args([
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-am",
            "remove website",
        ])
        .current_dir(&company_dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.test")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.test")
        .output()?;
    assert!(out.status.success());
    let admitted_after = Admitted::load(&home)?.generation;
    ports.maintain_conversations(&home, &admitted_after, now)?;
    assert!(
        website_chat::_store::authenticate_token(&home, "acme", "website", &created.bearer_token)?
            .is_none(),
        "removing a website connector must invalidate all of its visitor bearer tokens"
    );

    // Direct helper remains callable for immediate targeted revocation.
    let revoked = revoke_connector_conversations(&home, "acme", "website")?;
    assert_eq!(revoked, 0);

    let _ = shutdown.send(true);
    let _ = handle.await;
    Ok(())
}
