//! End-to-end WhatsApp + `visitor-assistance` + `CompanyConversationIntake` +
//! `mail-delivery` integration test.
//!
//! Exercises:
//! 1. `CompanyConversationIntake::verify_http` resolving ONLY narrow
//!    verification secrets (`app_secret`, `previous_app_secret`, `verify_token`)
//!    from the declaring company's secrets file (even when `access_token` is
//!    absent).
//! 2. `GET` Meta webhook handshake and signed `POST` delivery flowing into
//!    `ConversationHandler` (`admit: public_visitors`):
//!    - Unverified visitor sending a voice note receives the deterministic
//!      zero-AI greeting with ZERO Meta media downloads, ZERO transcription
//!      calls, ZERO typing indicators, and ZERO AI turns, while preserving
//!      `sender_display` from Meta's `contacts[].profile.name`.
//!    - Visitor provides email -> verification link sent over live loopback
//!      TLS SMTP -> link clicked via `handle_helpdesk_verify_http` -> channel
//!      verified.
//!    - Verified visitor sends a voice note -> best-effort Meta typing
//!      indicator (`status: "read"`, `typing_indicator: { type: "text" }`) +
//!      two-step Meta CDN download + OpenAI-compatible transcription -> jailed
//!      turn receives transcribed text and replies via Meta with WhatsApp
//!      Markdown formatting (`**bold**` -> `*bold*`).
//!    - Verified visitor sends a PDF document with caption -> jailed turn
//!      receives caption + named non-audio notice with zero binary download.
//!    - Late human reply via `send_helpdesk_reply` when Meta returns error
//!      `131047` (`ReplyWindowExpired`) -> falls back cleanly to verified
//!      email via `mail-delivery` (`HelpdeskReplyTransport::EmailFallback`).
//!    - Automated visitor reply encountering `131047` settles cleanly
//!      (`KeyedOutcome::Ack`) without endless JetStream retry.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use instrukt_company::connector_host::Connectors;
use instrukt_company::conversations::{
    CompanyConversationIntake, ConversationHandler, HelpdeskReplyRequest, HelpdeskReplyTransport,
    PublicVisitorHandlerArgs, VisitorRuntimeDeps, send_helpdesk_reply,
};
use instrukt_company::{KindBuildContext, RegisteredKind};
use instrukt_connector::{Connector, ConnectorError, Kind};
use instrukt_connector_whatsapp::{API_URL_SETTING, WHATSAPP_DECLARATION, WhatsAppKind};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, ConversationRoute,
    ConversationRouteDelivery, Current, Env, GLOBAL_SCHEMA_VERSION, SecretSource,
    install_connector_declarations, set_secret_in,
};
use instrukt_core::docs::{JailDocsOp, JailSpec, JailTool};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_core::index::{GlobalIndex, IndexEntry, IndexScope};
use instrukt_core::machine::MachineId;
use instrukt_outside::{CallMeter, Gate, Report};
use instrukt_runner::consumers::{KeyedDelivery, KeyedHandler, KeyedOutcome};
use instrukt_runner::interfaces::{
    ConversationHttpRequest, ConversationIngressRequest, ConversationIntake,
    ConversationVerifyOutcome,
};
use instrukt_runner::jailed::{
    AttemptCallbacks, AttemptFailure, AttemptResult, AttemptSpec, ContainerDriver, HelpdeskStore,
    McpToolCallRequest, McpToolExecutor, RecordingActivitySink, list_channels,
};
use instrukt_runner::runtime::RuntimeRegistry;
use instrukt_runner::webhooks::{HELPDESK_VERIFY_PREFIX, handle_helpdesk_verify_http};
use jiff::Timestamp;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use sha2::Sha256;
use tiny_http::{Header, Response, Server};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

type HmacSha256 = Hmac<Sha256>;
type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const MACHINE_ID: &str = "0123456789abcdef0123456789abcdef";
const PHONE_ID: &str = "15550009999";
const WA_ACCESS_TOKEN: &str = "wa-access-token-secret-xyz";
const WA_APP_SECRET: &str = "wa-app-secret-current-xyz";
const WA_VERIFY_TOKEN: &str = "wa-verify-token-xyz";

fn install_wa_declarations() {
    static DECLS: [&instrukt_connector::Declaration; 1] = [&WHATSAPP_DECLARATION];
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| install_connector_declarations(&DECLS));
}

fn build_whatsapp(ctx: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    WhatsAppKind::build(ctx.env, ctx.gate, ctx.meter, ctx.caller, ctx.mode)
}

fn wa_builders() -> Vec<RegisteredKind> {
    vec![RegisteredKind {
        declaration: &WHATSAPP_DECLARATION,
        build: build_whatsapp,
    }]
}

fn sign_body(secret: &str, body: &[u8]) -> String {
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return String::new();
    };
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

struct LoopbackSmtp {
    port: u16,
    ca_der: Vec<u8>,
    received: Arc<Mutex<Vec<(String, String)>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for LoopbackSmtp {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl LoopbackSmtp {
    async fn start() -> TestResult<Self> {
        instrukt_outside::http::ensure_crypto_provider();
        let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca_key = KeyPair::generate()?;
        let ca = CertifiedIssuer::self_signed(ca_params, ca_key)?;
        let ca_der = ca.der().to_vec();

        let leaf_params = CertificateParams::new(vec!["localhost".to_owned()])?;
        let leaf_key = KeyPair::generate()?;
        let leaf_cert = leaf_params.signed_by(&leaf_key, &ca)?;
        let tls_cfg = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![
                CertificateDer::from(leaf_cert.der().to_vec()),
                CertificateDer::from(ca_der.clone()),
            ],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der())),
        )?;

        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let rec_clone = Arc::clone(&received);
        let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));

        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let rec = Arc::clone(&rec_clone);
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(stream).await else {
                        return;
                    };
                    let (r, mut w) = tokio::io::split(tls);
                    let mut reader = BufReader::new(r);
                    let _ = w.write_all(b"220 localhost ESMTP\r\n").await;
                    let mut rcpt = String::new();
                    let mut line = String::new();
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                            break;
                        }
                        let upper = line.trim().to_ascii_uppercase();
                        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
                            let _ = w
                                .write_all(b"250-localhost\r\n250 AUTH PLAIN LOGIN\r\n")
                                .await;
                        } else if upper.starts_with("AUTH") {
                            let _ = w.write_all(b"235 Authentication successful\r\n").await;
                        } else if upper.starts_with("MAIL FROM:") {
                            let _ = w.write_all(b"250 OK\r\n").await;
                        } else if upper.starts_with("RCPT TO:") {
                            rcpt = line
                                .trim()
                                .trim_start_matches("RCPT TO:")
                                .trim_start_matches("rcpt to:")
                                .trim()
                                .trim_matches(['<', '>'])
                                .to_owned();
                            let _ = w.write_all(b"250 OK\r\n").await;
                        } else if upper == "DATA" {
                            let _ = w.write_all(b"354 End data with <CRLF>.<CRLF>\r\n").await;
                            let mut body = String::new();
                            loop {
                                line.clear();
                                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                                    break;
                                }
                                if line == ".\r\n" || line == ".\n" {
                                    break;
                                }
                                body.push_str(&line);
                            }
                            rec.lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push((rcpt.clone(), body));
                            let _ = w.write_all(b"250 OK queued\r\n").await;
                        } else if upper == "QUIT" {
                            let _ = w.write_all(b"221 Bye\r\n").await;
                            break;
                        } else {
                            let _ = w.write_all(b"250 OK\r\n").await;
                        }
                    }
                });
            }
        });

        Ok(Self {
            port,
            ca_der,
            received,
            task,
        })
    }

    fn messages(&self) -> Vec<(String, String)> {
        self.received
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

fn extract_verify_path(body: &str) -> Option<String> {
    let unfolded = body.replace("=\r\n", "").replace("=\n", "");
    let idx = unfolded.find(HELPDESK_VERIFY_PREFIX)?;
    let rest = &unfolded[idx..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
        .unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

struct FakeMetaAndStt {
    base_url: String,
    window_expired: Arc<AtomicBool>,
    media_fetches: Arc<AtomicUsize>,
    stt_calls: Arc<AtomicUsize>,
    sent_messages: Arc<Mutex<Vec<Value>>>,
    typing_indicators: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FakeMetaAndStt {
    fn start() -> TestResult<Self> {
        let server =
            Server::http("127.0.0.1:0").map_err(|e| format!("bind loopback meta/stt: {e}"))?;
        let port = server.server_addr().to_ip().ok_or("missing ip")?.port();
        let window_expired = Arc::new(AtomicBool::new(false));
        let media_fetches = Arc::new(AtomicUsize::new(0));
        let stt_calls = Arc::new(AtomicUsize::new(0));
        let sent_messages = Arc::new(Mutex::new(Vec::new()));
        let typing_indicators = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let exp_bg = Arc::clone(&window_expired);
        let media_bg = Arc::clone(&media_fetches);
        let stt_bg = Arc::clone(&stt_calls);
        let sent_bg = Arc::clone(&sent_messages);
        let typing_bg = Arc::clone(&typing_indicators);
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match server.recv_timeout(Duration::from_millis(25)) {
                    Ok(Some(mut req)) => {
                        let mut body = Vec::new();
                        let _ = req.as_reader().read_to_end(&mut body);
                        let url = req.url().to_owned();
                        let method = req.method().as_str().to_owned();

                        let (status, resp_body) = if url == "/v1/audio/transcriptions" {
                            stt_bg.fetch_add(1, Ordering::SeqCst);
                            (
                                200,
                                serde_json::to_vec(&json!({
                                    "text": "Where is my order number 42?"
                                }))
                                .unwrap_or_default(),
                            )
                        } else if method == "GET" && url.starts_with("/v22.0/voice-media-") {
                            media_bg.fetch_add(1, Ordering::SeqCst);
                            (
                                200,
                                serde_json::to_vec(&json!({
                                    "url": "https://lookaside.fbsbx.com/wa-cdn/voice.ogg",
                                    "mime_type": "audio/ogg",
                                    "file_size": 12
                                }))
                                .unwrap_or_default(),
                            )
                        } else if method == "GET" && url == "/wa-cdn/voice.ogg" {
                            media_bg.fetch_add(1, Ordering::SeqCst);
                            (200, b"OggS-audio!!".to_vec())
                        } else if method == "POST" && url == format!("/v22.0/{PHONE_ID}/messages") {
                            let val: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                            if val.get("status").and_then(Value::as_str) == Some("read") {
                                typing_bg
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .push(val);
                                (
                                    200,
                                    serde_json::to_vec(&json!({ "success": true }))
                                        .unwrap_or_default(),
                                )
                            } else if exp_bg.load(Ordering::SeqCst) {
                                (
                                    400,
                                    serde_json::to_vec(&json!({
                                        "error": {
                                            "code": 131047,
                                            "message": "Re-engagement message"
                                        }
                                    }))
                                    .unwrap_or_default(),
                                )
                            } else {
                                sent_bg.lock().unwrap_or_else(|e| e.into_inner()).push(val);
                                (
                                    200,
                                    serde_json::to_vec(&json!({
                                        "messages": [{ "id": "wamid.out-1" }]
                                    }))
                                    .unwrap_or_default(),
                                )
                            }
                        } else {
                            (404, b"{}".to_vec())
                        };

                        let mut resp = Response::from_data(resp_body).with_status_code(status);
                        if let Ok(h) = Header::from_bytes("Content-Type", "application/json") {
                            resp = resp.with_header(h);
                        }
                        if let Ok(h) = Header::from_bytes("Connection", "close") {
                            resp = resp.with_header(h);
                        }
                        let _ = req.respond(resp);
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            base_url: format!("http://127.0.0.1:{port}"),
            window_expired,
            media_fetches,
            stt_calls,
            sent_messages,
            typing_indicators,
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for FakeMetaAndStt {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct RecordingJailedDriver {
    seen_inputs: Arc<Mutex<Vec<String>>>,
}

impl ContainerDriver for RecordingJailedDriver {
    fn run_attempt(
        &self,
        spec: &AttemptSpec<'_>,
        _callbacks: &mut dyn AttemptCallbacks,
    ) -> Result<AttemptResult, AttemptFailure> {
        self.seen_inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(spec.input.to_owned());
        Ok(AttemptResult {
            container_id: "fake-wa-jail".into(),
            reply_text: format!("**Helpdesk reply** for: {}", spec.input),
            streamed_any_text: false,
        })
    }
}

struct NoopMcp;

impl McpToolExecutor for NoopMcp {
    fn call_customer_tool(&self, _req: McpToolCallRequest<'_>) -> Result<Value, String> {
        Ok(json!({ "customers": [] }))
    }
}

struct WhatsAppHostConnectors {
    home: Home,
    base_url: String,
    gate: Gate,
    meter: CallMeter,
}

impl Connectors for WhatsAppHostConnectors {
    fn open(
        &self,
        admitted: &Admitted,
        company: &ProjectSlug,
        connector: &str,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let base = self.base_url.clone();
        let kind = WhatsAppKind::build(
            &move |k| (k == API_URL_SETTING).then(|| base.clone()),
            self.gate.clone(),
            self.meter.clone(),
            "test.whatsapp.host",
            instrukt_connector::CallMode::LongLived,
        )?;
        let company_cfg = admitted
            .company(company)
            .ok_or_else(|| ConnectorError::new("company not admitted"))?;
        let decl = company_cfg
            .connectors
            .iter()
            .find(|c| c.key == connector)
            .ok_or_else(|| ConnectorError::new("connector not declared"))?;

        struct AdmittedSecrets<'a> {
            home: Home,
            company: &'a ProjectSlug,
        }
        impl instrukt_connector::SecretResolver for AdmittedSecrets<'_> {
            fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
                instrukt_core::config::resolve_secret_from(
                    &self.home,
                    &SecretSource::Company(self.company.clone()),
                    reference,
                )
                .map_err(|e| ConnectorError::new(e.to_string()))
            }
        }
        let secrets = AdmittedSecrets {
            home: self.home.clone(),
            company,
        };
        let mut declared = instrukt_connector::Declared::default();
        if let Some(mapping) = decl.entry.as_mapping() {
            for (k, v) in mapping {
                if let (Some(ks), Some(vs)) = (k.as_str(), v.as_str()) {
                    declared.insert_text(ks, vs);
                }
            }
        }
        kind.open(company.as_str(), connector, &declared, &secrets)
    }

    fn now(&self) -> Timestamp {
        self.gate.now()
    }
}

fn write_file_mkdir(path: &Path, bytes: &[u8]) -> TestResult {
    if let Some(parent) = path.parent() {
        fsx::create_dir_all(parent)?;
    }
    fsx::write(path, bytes)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whatsapp_end_to_end_intake_email_wall_voice_transcription_typing_and_131047_email_fallback()
-> TestResult {
    install_wa_declarations();
    let smtp = LoopbackSmtp::start().await?;
    let meta = FakeMetaAndStt::start()?;

    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    write_file_mkdir(
        home.machine_id_file().as_path(),
        format!("{MACHINE_ID}\n").as_bytes(),
    )?;

    // Global config with guest-local WhatsApp route and loopback transcription.
    write_file_mkdir(
        home.global_config().as_path(),
        format!(
            concat!(
                "schema_version: {g}\n",
                "nats:\n",
                "  local:\n",
                "    url: 'nats://127.0.0.1:4222'\n",
                "ingress:\n",
                "  computer: '{machine}'\n",
                "  port: 8787\n",
                "  url: 'https://acme-helpdesk.example.test'\n",
                "  conversations:\n",
                "    wa_support:\n",
                "      kind: whatsapp\n",
                "      computer: '{machine}'\n",
                "      company: acme\n",
                "      connector: whatsapp\n",
                "      registration:\n",
                "        phone_number_id: '{phone}'\n",
                "llm:\n",
                "  transcription:\n",
                "    url: '{stt_url}/v1'\n",
                "    model: 'whisper-test'\n",
            ),
            g = GLOBAL_SCHEMA_VERSION,
            machine = MACHINE_ID,
            phone = PHONE_ID,
            stt_url = meta.base_url,
        )
        .as_bytes(),
    )?;

    // Publish jailed public help-desk procedure in global index.
    let proc_src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/domain/company/procedure/public-help-desk.md");
    let proc_rel = PathBuf::from("company/procedure/public-help-desk.md");
    write_file_mkdir(&home.docs_dir().join(&proc_rel), &std::fs::read(&proc_src)?)?;
    let idx = GlobalIndex {
        schema_version: 4,
        snippets: vec![IndexEntry {
            id: SnippetId::parse("company/procedure/public-help-desk")?,
            scope: IndexScope::Global,
            domain: "company".into(),
            taxonomy: "procedure".into(),
            description: "Public help desk procedure.".into(),
            visibility: Some("internal".into()),
            path: proc_rel,
            source_project: ProjectSlug::parse("instrukt-release")?,
            delivered_by: Vec::new(),
            superseded_by: Vec::new(),
            activation_trigger: None,
            role: None,
            subscriptions: Vec::new(),
            subscription_home: None,
            subscription_identity: Default::default(),
            subscription_attendance: Default::default(),
            required_reads: Vec::new(),
            parameters: Vec::new(),
            interruptible: false,
            default_schedule: None,
            default_catch_up: None,
            default_subscriptions: Vec::new(),
            jail: Some(JailSpec {
                tools: vec![
                    JailTool::Docs(JailDocsOp::Index),
                    JailTool::Docs(JailDocsOp::Get),
                    JailTool::Cli(ProjectSlug::parse("helpdesk-hand-over")?),
                ],
            }),
            content_sha256: None,
            compressed_source_sha256: None,
            compressed_content_sha256: None,
        }],
    };
    write_file_mkdir(
        home.index_file().as_path(),
        serde_yaml_ng::to_string(&idx)?.as_bytes(),
    )?;

    // Committed company home with WhatsApp connector (`admit: public_visitors`) + email + jailed_runtime + helpdesk.
    let acme = ProjectSlug::parse("acme")?;
    let company_dir = home.company_dir(&acme);
    fsx::create_dir_all(&company_dir)?;
    write_file_mkdir(
        &company_dir.join(COMPANY_DOCUMENT),
        format!(
            concat!(
                "schema_version: {c}\n",
                "company: acme\n",
                "email:\n",
                "  host: localhost\n",
                "  port: {smtp_port}\n",
                "  tls: implicit\n",
                "  username: mailer@acme.test\n",
                "  password: '${{SMTP_PASS}}'\n",
                "  from: support@acme.test\n",
                "jailed_runtime:\n",
                "  candidates:\n",
                "    - provider: openrouter\n",
                "      model: google/gemini-2.5-flash\n",
                "      api_key: '${{JAIL_KEY_1}}'\n",
                "helpdesk:\n",
                "  assistant_name: 'Acme Support'\n",
                "  owner_name: 'Team Acme'\n",
                "  quiet_window: 30m\n",
                "  verification_ttl: 30m\n",
                "  handover:\n",
                "    email: 'owner@acme.example.test'\n",
                "connectors:\n",
                "  whatsapp:\n",
                "    handle: '@acme-wa'\n",
                "    admit: public_visitors\n",
                "    phone_number_id: '{phone}'\n",
                "    access_token: '${{WA_ACCESS_TOKEN}}'\n",
                "    app_secret: '${{WA_APP_SECRET}}'\n",
                "    verify_token: '${{WA_VERIFY_TOKEN}}'\n",
            ),
            c = COMPANY_SCHEMA_VERSION,
            smtp_port = smtp.port,
            phone = PHONE_ID,
        )
        .as_bytes(),
    )?;
    write_file_mkdir(
        &company_dir.join(".gitignore"),
        b"secrets.env\n.instrukt/\n",
    )?;
    instrukt_test_support::repo::git(&company_dir, ["init", "--quiet", "--initial-branch=main"])?;
    instrukt_test_support::repo::git(&company_dir, ["add", "--all"])?;
    instrukt_test_support::repo::git(&company_dir, ["commit", "--quiet", "-m", "init acme"])?;

    let company_source = SecretSource::Company(acme.clone());
    set_secret_in(&home, &company_source, "WA_ACCESS_TOKEN", WA_ACCESS_TOKEN)?;
    set_secret_in(&home, &company_source, "WA_APP_SECRET", WA_APP_SECRET)?;
    set_secret_in(&home, &company_source, "WA_VERIFY_TOKEN", WA_VERIFY_TOKEN)?;
    set_secret_in(&home, &company_source, "SMTP_PASS", "smtp-secret")?;
    set_secret_in(&home, &company_source, "JAIL_KEY_1", "sk-jail-1")?;

    let loaded_check = Admitted::load(&home)?;
    assert!(
        loaded_check.generation.company(&acme).is_some(),
        "company acme must be admitted; findings: {:?}",
        loaded_check.findings
    );

    let now: Timestamp = "2026-12-21T12:00:00Z".parse()?;
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);
    let gate = Gate::new(
        Arc::clone(&clock),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter = CallMeter::new();
    let env = Env::from_pairs([(API_URL_SETTING, meta.base_url.clone())]);

    let intake = CompanyConversationIntake::new(
        wa_builders(),
        env.clone(),
        meter.clone(),
        Arc::clone(&clock),
    );

    let mut reg_map = BTreeMap::new();
    reg_map.insert("phone_number_id".to_owned(), PHONE_ID.to_owned());
    let route = ConversationRoute {
        route: "wa_support".to_owned(),
        kind: "whatsapp".to_owned(),
        ingress_computer: MachineId::parse(MACHINE_ID).expect("id"),
        delivery: ConversationRouteDelivery::Local,
        company: acme.clone(),
        connector: ProjectSlug::parse("whatsapp")?,
        registration: reg_map,
    };

    // 1. GET subscription handshake succeeds without WA_ACCESS_TOKEN present!
    let handshake_outcome = intake
        .verify_http(ConversationIngressRequest {
            home: &home,
            route: &route,
            http: ConversationHttpRequest::Handshake {
                query: &format!(
                    "hub.mode=subscribe&hub.verify_token={WA_VERIFY_TOKEN}&hub.challenge=CHALLENGE-OK-42"
                ),
            },
            deadline: Instant::now() + Duration::from_secs(5),
        })
        .await?;
    match handshake_outcome {
        ConversationVerifyOutcome::Challenge(ch) => assert_eq!(ch, "CHALLENGE-OK-42"),
        other => return Err(format!("expected Challenge, got {other:?}").into()),
    }

    // Now set WA_ACCESS_TOKEN for outbound connector operations and load admitted config.
    set_secret_in(&home, &company_source, "WA_ACCESS_TOKEN", WA_ACCESS_TOKEN)?;

    let loaded = Admitted::load(&home)?;
    let current = Current::new(loaded.generation);
    let inputs = Arc::new(Mutex::new(Vec::new()));
    let driver = Arc::new(RecordingJailedDriver {
        seen_inputs: Arc::clone(&inputs),
    });
    let connectors = Arc::new(WhatsAppHostConnectors {
        home: home.clone(),
        base_url: meta.base_url.clone(),
        gate: gate.clone(),
        meter: meter.clone(),
    });
    let handler = ConversationHandler::with_public_visitor_args(PublicVisitorHandlerArgs {
        home: home.clone(),
        current,
        connectors,
        env,
        runtimes: Arc::new(RuntimeRegistry::default()),
        clock: Arc::clone(&clock),
        visitor_deps: VisitorRuntimeDeps {
            driver,
            mcp_executor: Arc::new(NoopMcp),
            activity_sink: Arc::new(RecordingActivitySink::new()),
            meter: meter.clone(),
            extra_smtp_root_ca_der: Some(Arc::new(smtp.ca_der.clone())),
            verification_base_url_override: None,
        },
    });
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    // Helper: push signed Meta webhook through CompanyConversationIntake -> ConversationHandler.
    let deliver_signed = |payload_json: Value| {
        let intake_ref = &intake;
        let handler_ref = &handler;
        let home_ref = &home;
        let route_ref = &route;
        let rx = shutdown_rx.clone();
        async move {
            let body = serde_json::to_vec(&payload_json).expect("json");
            let sig = sign_body(WA_APP_SECRET, &body);
            let outcome = intake_ref
                .verify_http(ConversationIngressRequest {
                    home: home_ref,
                    route: route_ref,
                    http: ConversationHttpRequest::Delivery {
                        headers: &[("X-Hub-Signature-256".to_owned(), sig)],
                        body: &body,
                    },
                    deadline: Instant::now() + Duration::from_secs(5),
                })
                .await
                .expect("verify_http");
            let ConversationVerifyOutcome::Messages(subs) = outcome else {
                panic!("expected Messages");
            };
            let mut outcomes = Vec::new();
            for (idx, sub) in subs.into_iter().enumerate() {
                let delivery = KeyedDelivery {
                    payload: sub.payload,
                    sequence: (idx + 1) as u64,
                    delivered: 1,
                    published: now,
                };
                outcomes.push(handler_ref.handle(delivery, rx.clone()).await);
            }
            outcomes
        }
    };

    // 2. Unverified visitor sends voice note -> deterministic zero-AI greeting, ZERO media/STT/AI calls!
    let outcomes = deliver_signed(json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "field": "messages",
                "value": {
                    "metadata": { "phone_number_id": PHONE_ID },
                    "contacts": [{ "wa_id": "31612345678", "profile": { "name": "Lina Visitor" } }],
                    "messages": [{
                        "from": "31612345678",
                        "id": "wamid.unverified-voice",
                        "timestamp": "1766318400",
                        "type": "audio",
                        "audio": { "id": "voice-media-1", "mime_type": "audio/ogg", "voice": true }
                    }]
                }
            }]
        }]
    }))
    .await;
    assert_eq!(outcomes, vec![KeyedOutcome::Ack]);
    assert_eq!(
        meta.media_fetches.load(Ordering::SeqCst),
        0,
        "unverified visitor must never trigger media fetch"
    );
    assert_eq!(
        meta.stt_calls.load(Ordering::SeqCst),
        0,
        "unverified visitor must never trigger transcription"
    );
    assert_eq!(
        inputs.lock().expect("lock").len(),
        0,
        "unverified visitor must spend zero AI turns"
    );
    assert_eq!(
        meta.typing_indicators.lock().expect("lock").len(),
        0,
        "unverified email wall must skip typing indicator"
    );
    assert_eq!(meta.sent_messages.lock().expect("lock").len(), 1);

    // Confirm sender_display and registration-namespaced conversation were recorded on the helpdesk channel!
    let helpdesk_store = HelpdeskStore::new(&home);
    let channels = list_channels(&helpdesk_store, &acme)?;
    assert_eq!(channels.len(), 1);
    let ch = &channels[0];
    assert!(ch.conversation.starts_with("push:"));
    assert!(ch.conversation.ends_with(":31612345678"));
    assert_eq!(ch.sender_display.as_deref(), Some("Lina Visitor"));

    // 3. Visitor provides email address -> verification email sent via loopback TLS SMTP.
    let outcomes = deliver_signed(json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "field": "messages",
                "value": {
                    "metadata": { "phone_number_id": PHONE_ID },
                    "messages": [{
                        "from": "31612345678",
                        "id": "wamid.email-msg",
                        "timestamp": "1766318410",
                        "type": "text",
                        "text": { "body": "My email is lina@customer.example.test" }
                    }]
                }
            }]
        }]
    }))
    .await;
    assert_eq!(outcomes, vec![KeyedOutcome::Ack]);
    let emails = smtp.messages();
    assert_eq!(emails.len(), 1);
    assert!(emails[0].0.contains("lina@customer.example.test"));
    let verify_path = extract_verify_path(&emails[0].1).ok_or("missing verification URL")?;

    // Click verification landing endpoint (`POST` confirmation) -> marks channel verified.
    let (v_status, _, _) = handle_helpdesk_verify_http(
        &home,
        "POST",
        &verify_path,
        Some("https://acme-helpdesk.example.test"),
        Some("same-origin"),
        now,
    );
    assert_eq!(v_status, 200);

    // 4. Verified visitor sends a voice note -> typing indicator + media fetch + STT transcription + jailed turn!
    let outcomes = deliver_signed(json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "field": "messages",
                "value": {
                    "metadata": { "phone_number_id": PHONE_ID },
                    "messages": [{
                        "from": "31612345678",
                        "id": "wamid.verified-voice",
                        "timestamp": "1766318420",
                        "type": "audio",
                        "audio": { "id": "voice-media-2", "mime_type": "audio/ogg", "voice": true }
                    }]
                }
            }]
        }]
    }))
    .await;
    assert_eq!(outcomes, vec![KeyedOutcome::Ack]);
    assert_eq!(
        meta.media_fetches.load(Ordering::SeqCst),
        2,
        "metadata + CDN download"
    );
    assert_eq!(
        meta.stt_calls.load(Ordering::SeqCst),
        1,
        "transcription called once"
    );
    assert_eq!(
        meta.typing_indicators.lock().expect("lock").len(),
        1,
        "typing indicator sent for live verified turn"
    );
    assert_eq!(
        meta.typing_indicators.lock().expect("lock")[0]["message_id"],
        "wamid.verified-voice"
    );
    let recorded_inputs = inputs.lock().expect("lock").clone();
    assert!(
        recorded_inputs
            .iter()
            .any(|p| p.contains("Where is my order number 42?")),
        "jailed turn must receive transcribed voice note; got {recorded_inputs:?}"
    );
    // Reply formatting converted `**Helpdesk reply**` -> `*Helpdesk reply*`
    let last_sent = meta
        .sent_messages
        .lock()
        .expect("lock")
        .last()
        .cloned()
        .ok_or("missing reply")?;
    assert!(
        last_sent["text"]["body"]
            .as_str()
            .unwrap_or_default()
            .contains("*Helpdesk reply*"),
        "WhatsApp reply must convert Markdown bold to *bold*: {last_sent}"
    );

    // 5. Verified visitor sends a document with caption -> named notice + caption, zero extra media fetch.
    let fetches_before_doc = meta.media_fetches.load(Ordering::SeqCst);
    let outcomes = deliver_signed(json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "field": "messages",
                "value": {
                    "metadata": { "phone_number_id": PHONE_ID },
                    "messages": [{
                        "from": "31612345678",
                        "id": "wamid.verified-doc",
                        "timestamp": "1766318430",
                        "type": "document",
                        "document": {
                            "id": "doc-media-1",
                            "mime_type": "application/pdf",
                            "filename": "receipt.pdf",
                            "caption": "Here is my receipt"
                        }
                    }]
                }
            }]
        }]
    }))
    .await;
    assert_eq!(outcomes, vec![KeyedOutcome::Ack]);
    assert_eq!(
        meta.media_fetches.load(Ordering::SeqCst),
        fetches_before_doc,
        "text-only jailed turn must not fetch non-audio binary bytes"
    );
    let last_input = inputs
        .lock()
        .expect("lock")
        .last()
        .cloned()
        .unwrap_or_default();
    assert!(last_input.contains("Here is my receipt"));
    assert!(last_input.contains("receipt.pdf"));

    // 6. Meta 24-hour customer-service window closes (131047):
    //    (a) Human operator reply via `send_helpdesk_reply` falls back to verified email via `mail-delivery`!
    meta.window_expired.store(true, Ordering::SeqCst);
    let refreshed_channels = list_channels(&helpdesk_store, &acme)?;
    let refreshed_ch = refreshed_channels.first().ok_or("missing channel")?;
    let receipt = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &home,
        company: &acme,
        channel_ref: &refreshed_ch.channel_ref,
        text: "Hi Lina, we followed up on your order after the 24h window.",
        builders: &wa_builders(),
        env_lookup: &|k| (k == API_URL_SETTING).then(|| meta.base_url.clone()),
        meter: &meter,
        now,
        extra_smtp_root_ca_der: Some(&smtp.ca_der),
    })?;
    assert_eq!(receipt.transport, HelpdeskReplyTransport::EmailFallback);

    let emails_after = smtp.messages();
    assert_eq!(emails_after.len(), 2, "fallback email must be delivered");
    assert!(emails_after[1].0.contains("lina@customer.example.test"));
    assert!(emails_after[1].1.contains("followed up on your order"));

    //    (b) Automated visitor reply encountering 131047 settles cleanly (`KeyedOutcome::Ack`) without JetStream retry!
    let outcomes = deliver_signed(json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "changes": [{
                "field": "messages",
                "value": {
                    "metadata": { "phone_number_id": PHONE_ID },
                    "messages": [{
                        "from": "31612345678",
                        "id": "wamid.late-auto",
                        "timestamp": "1766318440",
                        "type": "text",
                        "text": { "body": "One more question" }
                    }]
                }
            }]
        }]
    }))
    .await;
    assert_eq!(
        outcomes,
        vec![KeyedOutcome::Ack],
        "expired-window automated reply must settle without endless JetStream retries"
    );

    Ok(())
}
