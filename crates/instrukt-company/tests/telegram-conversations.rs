//! End-to-end `instrukt-company` integration tests for `instrukt-connector-telegram`:
//! - Real `TelegramKind` + real `Ports::start` + real `HostInbox::retain_pending`
//!   plus real `ConversationHandler`, `HelpdeskStore`, and loopback TLS SMTP
//!   against a local loopback `tiny_http` Telegram Bot API stand-in.
//! - Covers `UC-TG6` (public visitor round-trip with anonymous numeric identity,
//!   display name preservation, and >4,096 char split HTML replies), expired
//!   pending update handling (`ANSWERING_BOUND`), strict `ChannelClosed` email
//!   fallback & partial-piece protection in `send_helpdesk_reply`, and
//!   `members` / `admins_only` fail-closed refusal with zero `getFile` calls.

use std::collections::VecDeque;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use instrukt_company::connector_host::Connectors;
use instrukt_company::conversations::{
    ConversationHandler, HelpdeskReplyRequest, HelpdeskReplyTransport, InboundConversationMessage,
    Ports, PublicVisitorHandlerArgs, VisitorRuntimeDeps, VisitorTrigger, send_helpdesk_reply,
};
use instrukt_company::{KindBuildContext, RegisteredKind};
use instrukt_connector::{
    Attachment, CallMode, Connector, ConnectorError, Declaration, Field, Incoming, Kind, Rule,
    Transport,
};
use instrukt_connector_telegram::{
    API_URL_SETTING, TELEGRAM_DECLARATION, TelegramConnector, TelegramEndpoint, TelegramKind,
};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Current, Env, GLOBAL_SCHEMA_VERSION,
    PROJECT_SCHEMA_VERSION, SecretSource, install_connector_declarations, set_secret_in,
};
use instrukt_core::docs::{JailDocsOp, JailSpec, JailTool};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_core::index::{GlobalIndex, IndexEntry, IndexScope};
use instrukt_outside::{CallMeter, Gate, Report};
use instrukt_runner::consumers::{KeyedDelivery, KeyedHandler, KeyedOutcome};
use instrukt_runner::interfaces::{
    CompanyPorts, CompanyStart, ConversationConsumerContext, ConversationPublisher,
};
use instrukt_runner::jailed::{
    AttemptCallbacks, AttemptFailure, AttemptResult, AttemptSpec, ContainerDriver, HelpdeskStore,
    McpToolCallRequest, McpToolExecutor, MintVerificationOutcome, RecordingActivitySink,
    VisitorChannelInput, VisitorChannelState, channel_ref_for, load_channel,
    mint_verification_token,
};
use instrukt_runner::runtime::RuntimeRegistry;
use instrukt_runner::webhooks::{HELPDESK_VERIFY_PREFIX, handle_helpdesk_verify_request};
use jiff::{SignedDuration, Timestamp};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use tiny_http::{Header, Response, Server, StatusCode};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

static SLACK_DECL: Declaration = Declaration {
    key: "slack",
    transport: Transport::Connection,
    message_chars: 4_000,
    setup: "Internal Slack connector fixture.",
    manifest: None,
    fields: &[Field {
        name: "bot_token",
        rule: Rule::SecretReference {
            required: true,
            source: "Slack bot token",
        },
    }],
};

static TELEGRAM_DECLS: [&Declaration; 2] = [&TELEGRAM_DECLARATION, &SLACK_DECL];

fn install_telegram_declaration() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| install_connector_declarations(&TELEGRAM_DECLS));
}

fn build_telegram_kind(ctx: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    TelegramKind::build(ctx.env, ctx.gate, ctx.meter, ctx.caller, ctx.mode)
}

fn telegram_builders() -> Vec<RegisteredKind> {
    vec![RegisteredKind {
        declaration: &TELEGRAM_DECLARATION,
        build: build_telegram_kind,
    }]
}

/// Connectors directory opening real `TelegramConnector` instances pointed at
/// the local loopback Telegram stand-in.
struct DirectTelegramConnectors {
    endpoint: TelegramEndpoint,
    bot_token: String,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Connectors for DirectTelegramConnectors {
    fn open(
        &self,
        _admitted: &Admitted,
        company: &ProjectSlug,
        key: &str,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let conn = TelegramConnector::open_direct(
            company.as_str(),
            key,
            self.endpoint.clone(),
            self.bot_token.clone(),
        )?;
        Ok(Box::new(conn))
    }

    fn now(&self) -> Timestamp {
        (self.clock)()
    }
}

// ---------------------------------------------------------------------
// Loopback Telegram Bot API stand-in
// ---------------------------------------------------------------------

struct MockResp {
    status: u16,
    body: Vec<u8>,
}

impl MockResp {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            body: serde_json::to_vec(&value).unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone)]
struct RecordedReq {
    path: String,
    body: String,
}

type HandlerFn = Arc<dyn Fn(&RecordedReq) -> MockResp + Send + Sync>;

struct FakeTelegramApi {
    base_url: String,
    requests: Arc<Mutex<Vec<RecordedReq>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FakeTelegramApi {
    fn start(handler: HandlerFn) -> TestResult<Self> {
        let server = Server::http("127.0.0.1:0").map_err(|e| e.to_string())?;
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
                match server.recv_timeout(Duration::from_millis(20)) {
                    Ok(Some(mut req)) => {
                        let mut body = String::new();
                        let _ = req.as_reader().read_to_string(&mut body);
                        let recorded = RecordedReq {
                            path: req.url().to_owned(),
                            body,
                        };
                        requests_bg
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(recorded.clone());
                        let reply = handler(&recorded);
                        let mut resp = Response::from_data(reply.body)
                            .with_status_code(StatusCode(reply.status));
                        if let Ok(hdr) = Header::from_bytes("Content-Type", "application/json") {
                            resp = resp.with_header(hdr);
                        }
                        let _ = req.respond(resp);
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

    fn requests(&self) -> Vec<RecordedReq> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn sent_messages(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| r.path.ends_with("/sendMessage"))
            .filter_map(|r| serde_json::from_str(&r.body).ok())
            .collect()
    }
}

impl Drop for FakeTelegramApi {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// ---------------------------------------------------------------------
// Loopback implicit-TLS SMTP test server
// ---------------------------------------------------------------------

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
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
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
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

// ---------------------------------------------------------------------
// Recording publisher, fake jailed driver, fake MCP lookup
// ---------------------------------------------------------------------

struct RecordingPublisher {
    published: Mutex<Vec<(String, Vec<u8>)>>,
}

impl RecordingPublisher {
    fn new() -> Self {
        Self {
            published: Mutex::new(Vec::new()),
        }
    }

    fn messages(&self) -> Vec<InboundConversationMessage> {
        self.published
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter_map(|(_, bytes)| serde_json::from_slice(bytes).ok())
            .collect()
    }
}

impl ConversationPublisher for RecordingPublisher {
    fn publish(&self, msg_id: &str, payload: Vec<u8>) -> Result<(), String> {
        self.published
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((msg_id.to_owned(), payload));
        Ok(())
    }
}

struct LongMarkdownJailedDriver {
    calls: AtomicUsize,
}

impl ContainerDriver for LongMarkdownJailedDriver {
    fn run_attempt(
        &self,
        spec: &AttemptSpec,
        _callbacks: &mut dyn AttemptCallbacks,
    ) -> Result<AttemptResult, AttemptFailure> {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let reply_text = if idx == 0 {
            let body = "a".repeat(4_200);
            format!("**Welcome** to help desk!\n\n{body}")
        } else {
            format!("Follow-up handled for `{}`", spec.input)
        };
        Ok(AttemptResult {
            container_id: format!("fake-tg-jail-{idx}"),
            reply_text,
            streamed_any_text: false,
        })
    }
}

struct EmptyMcp;

impl McpToolExecutor for EmptyMcp {
    fn call_customer_tool(&self, _req: McpToolCallRequest<'_>) -> Result<Value, String> {
        Ok(json!({ "customers": [] }))
    }
}

// ---------------------------------------------------------------------
// Home fixture builder
// ---------------------------------------------------------------------

const TEST_BOT_TOKEN: &str = "555000:TG_TEST_SECRET_TOKEN";

fn write_file_mkdir(path: &Path, data: &[u8]) -> TestResult {
    if let Some(parent) = path.parent() {
        fsx::create_dir_all(parent)?;
    }
    fsx::write(path, data)?;
    Ok(())
}

fn git_init_commit(dir: &Path) -> TestResult {
    if !dir.join(".git").exists() {
        instrukt_test_support::repo::git(dir, ["init", "--quiet", "--initial-branch=main"])?;
    }
    instrukt_test_support::repo::git(dir, ["add", "--all"])?;
    instrukt_test_support::repo::git(dir, ["commit", "--quiet", "-m", "commit fixture"])?;
    Ok(())
}

struct TelegramCompanyFixture {
    _tmp: tempfile::TempDir,
    home: Home,
    company: ProjectSlug,
    api_base_url: String,
    env: Env,
    current: Current,
    clock: Arc<Mutex<Timestamp>>,
}

impl TelegramCompanyFixture {
    fn new(api_base_url: &str, smtp_port: u16, admit_mode: &str) -> TestResult<Self> {
        install_telegram_declaration();
        let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(tmp.path().to_path_buf());
        fsx::create_dir_all(home.root())?;

        let global_yaml = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nticks: off\nnats:\n  local:\n    url: nats://127.0.0.1:4222\ningress:\n  url: https://in-acme.example.test\n"
        );
        fsx::write(home.global_config(), global_yaml)?;

        let company = ProjectSlug::parse("acme")?;
        let company_root = home.company_dir(&company);
        let docs_dir = company_root.join("docs");
        fsx::create_dir_all(&docs_dir)?;

        let project_yaml =
            format!("schema_version: {PROJECT_SCHEMA_VERSION}\ncompany:\n  owner: acme-org\n");
        write_file_mkdir(&company_root.join("project.yaml"), project_yaml.as_bytes())?;

        let company_yaml = format!(
            "\
schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
email:
  host: localhost
  port: {smtp_port}
  tls: implicit
  username: mailer@acme.example.test
  password: ${{SMTP_PASS}}
  from: support@acme.example.test
jailed_runtime:
  candidates:
    - provider: openrouter
      model: google/gemini-2.5-flash
      api_key: ${{JAIL_KEY}}
helpdesk:
  assistant_name: Acme Support
  owner_name: Alice
  quiet_window: 30m
  verification_ttl: 30m
  handover:
    connector: slack
    target: alice@acme.example.test
connectors:
  slack:
    handle: \"@office\"
    admit: members
    bot_token: ${{SLACK_BOT}}
  telegram:
    handle: \"@support\"
    admit: {admit_mode}
    bot_token: ${{TG_BOT_TOKEN}}
"
        );
        write_file_mkdir(
            &company_root.join(COMPANY_DOCUMENT),
            company_yaml.as_bytes(),
        )?;
        write_file_mkdir(
            &docs_dir.join("public-faq.md"),
            b"---\ndescription: Public FAQ\nvisibility: public\n---\n# FAQ\nSupport hours: 24/7.\n",
        )?;
        git_init_commit(&company_root)?;

        set_secret_in(
            &home,
            &SecretSource::Company(company.clone()),
            "TG_BOT_TOKEN",
            TEST_BOT_TOKEN,
        )?;
        set_secret_in(
            &home,
            &SecretSource::Company(company.clone()),
            "SLACK_BOT",
            "xoxb-test-slack-token",
        )?;
        set_secret_in(
            &home,
            &SecretSource::Company(company.clone()),
            "SMTP_PASS",
            "secret-pass",
        )?;
        set_secret_in(
            &home,
            &SecretSource::Company(company.clone()),
            "JAIL_KEY",
            "test-jail-api-key",
        )?;

        let proc_src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/domain/company/procedure/public-help-desk.md");
        let proc_rel = PathBuf::from("company/procedure/public-help-desk.md");
        write_file_mkdir(&home.docs_dir().join(&proc_rel), &std::fs::read(&proc_src)?)?;
        let agent_proc_rel = PathBuf::from("company/procedure/assistance.md");
        write_file_mkdir(
            &home.docs_dir().join(&agent_proc_rel),
            b"---\ndescription: Company assistance.\nrole: company-agent\n---\n# Assistance\nHelp company members.\n",
        )?;
        let pub_rel = PathBuf::from("project/company-acme/concept/faq.md");
        write_file_mkdir(
            &home.docs_dir().join(&pub_rel),
            b"---\ndescription: Public FAQ\nvisibility: public\n---\n# FAQ\nSupport hours: 24/7.\n",
        )?;

        let idx = GlobalIndex {
            schema_version: 4,
            snippets: vec![
                IndexEntry {
                    id: SnippetId::parse("company/procedure/assistance")?,
                    scope: IndexScope::Global,
                    domain: "company".into(),
                    taxonomy: "procedure".into(),
                    description: "Company assistance.".into(),
                    visibility: Some("internal".into()),
                    path: agent_proc_rel,
                    source_project: ProjectSlug::parse("instrukt-release")?,
                    delivered_by: Vec::new(),
                    superseded_by: Vec::new(),
                    activation_trigger: None,
                    role: Some("company-agent".into()),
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
                    jail: None,
                    content_sha256: None,
                    compressed_source_sha256: None,
                    compressed_content_sha256: None,
                },
                IndexEntry {
                    id: SnippetId::parse("project/company-acme/concept/faq")?,
                    scope: IndexScope::Local,
                    domain: "project".into(),
                    taxonomy: "concept".into(),
                    description: "Public FAQ.".into(),
                    visibility: Some("public".into()),
                    path: pub_rel,
                    source_project: ProjectSlug::parse("company-acme")?,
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
                    jail: None,
                    content_sha256: None,
                    compressed_source_sha256: None,
                    compressed_content_sha256: None,
                },
                IndexEntry {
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
                },
            ],
        };
        write_file_mkdir(
            &home.index_file(),
            serde_yaml_ng::to_string(&idx)?.as_bytes(),
        )?;

        let loaded = Admitted::load(&home)?;
        assert!(
            loaded.generation.company(&company).is_some(),
            "company not admitted; findings={:?}",
            loaded.findings
        );
        let current = Current::new(loaded.generation);

        let env = Env::from_pairs([(API_URL_SETTING, api_base_url)]);
        let clock = Arc::new(Mutex::new("2026-12-21T10:00:00Z".parse::<Timestamp>()?));
        Ok(Self {
            _tmp: tmp,
            home,
            company,
            api_base_url: api_base_url.to_owned(),
            env,
            current,
            clock,
        })
    }

    fn clock_fn(&self) -> Arc<dyn Fn() -> Timestamp + Send + Sync> {
        let clock = Arc::clone(&self.clock);
        Arc::new(move || {
            *clock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
    }

    fn now(&self) -> Timestamp {
        *self
            .clock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn direct_connectors(&self) -> TestResult<Arc<dyn Connectors>> {
        let url = self.api_base_url.clone();
        let lookup = move |k: &str| (k == API_URL_SETTING).then(|| url.clone());
        let gate = Gate::new(self.clock_fn(), Arc::new(Instant::now), Report::to(|_| {}));
        let endpoint = TelegramEndpoint::from_lookup_metered(
            &lookup,
            gate,
            CallMeter::new(),
            "connector.telegram",
            CallMode::LongLived,
        )?;
        Ok(Arc::new(DirectTelegramConnectors {
            endpoint,
            bot_token: TEST_BOT_TOKEN.to_owned(),
            clock: self.clock_fn(),
        }))
    }
}

async fn deliver(
    handler: &dyn KeyedHandler,
    wire: &InboundConversationMessage,
    now: Timestamp,
) -> TestResult<KeyedOutcome> {
    let (_tx, rx) = watch::channel(false);
    Ok(handler
        .handle(
            KeyedDelivery {
                payload: serde_json::to_vec(wire)?,
                sequence: 1,
                delivered: 1,
                published: now,
            },
            rx,
        )
        .await)
}

// spec: project/instrukt/spec/feature/company/telegram-conversations UC-TG6
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uc_tg6_public_visitor_round_trip_preserves_anonymous_identity_and_splits_html_replies()
-> TestResult {
    let smtp = LoopbackSmtp::start().await?;
    let next_msg_id = Arc::new(AtomicUsize::new(900));
    let next_msg_id_bg = Arc::clone(&next_msg_id);
    let now: Timestamp = "2026-12-21T10:00:00Z".parse()?;
    let now_sec = now.as_second();
    // Batch 1 includes ignored noise updates (edited message, bot-authored message,
    // group/supergroup chat message, channel post) alongside the real private `/start`
    // from anonymous user 777001 so filtering is proven directly in UC-TG6's binding.
    let update_queue: Arc<Mutex<VecDeque<Value>>> = Arc::new(Mutex::new(VecDeque::from([json!([
        {
            "update_id": 496,
            "edited_message": {
                "message_id": 90,
                "date": now_sec,
                "chat": {"id": 777001, "type": "private"},
                "from": {"id": 777001, "is_bot": false, "first_name": "Mira"},
                "text": "edited noise"
            }
        },
        {
            "update_id": 497,
            "message": {
                "message_id": 91,
                "date": now_sec,
                "chat": {"id": 777099, "type": "private"},
                "from": {"id": 777099, "is_bot": true, "first_name": "NoiseBot"},
                "text": "bot noise"
            }
        },
        {
            "update_id": 498,
            "message": {
                "message_id": 92,
                "date": now_sec,
                "chat": {"id": -100777001, "type": "supergroup"},
                "from": {"id": 777001, "is_bot": false, "first_name": "Mira"},
                "text": "group chat noise"
            }
        },
        {
            "update_id": 499,
            "channel_post": {
                "message_id": 93,
                "date": now_sec,
                "chat": {"id": -100777002, "type": "channel"},
                "text": "channel broadcast noise"
            }
        },
        {
            "update_id": 500,
            "message": {
                "message_id": 1,
                "date": now_sec,
                "chat": {"id": 777001, "type": "private"},
                "from": {"id": 777001, "is_bot": false, "first_name": "Mira"},
                "text": "/start"
            }
        }
    ])])));
    let queue_bg = Arc::clone(&update_queue);

    let tg = FakeTelegramApi::start(Arc::new(move |req| {
        if req.path.ends_with("/getMe") {
            MockResp::json(
                200,
                json!({"ok": true, "result": {"id": 555000, "is_bot": true, "first_name": "AcmeBot", "username": "acme_bot"}}),
            )
        } else if req.path.ends_with("/getUpdates") {
            let batch = queue_bg
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop_front();
            match batch {
                Some(items) => MockResp::json(200, json!({"ok": true, "result": items})),
                None => {
                    if req.body.contains("\"timeout\":25") {
                        thread::sleep(Duration::from_millis(40));
                    }
                    MockResp::json(200, json!({"ok": true, "result": []}))
                }
            }
        } else if req.path.ends_with("/sendMessage") {
            let id = next_msg_id_bg.fetch_add(1, Ordering::SeqCst);
            MockResp::json(
                200,
                json!({"ok": true, "result": {"message_id": id, "date": now_sec + 5, "chat": {"id": 777001, "type": "private"}}}),
            )
        } else {
            MockResp::json(200, json!({"ok": true, "result": true}))
        }
    }))?;

    let fx = TelegramCompanyFixture::new(&tg.base_url, smtp.port, "public_visitors")?;
    let publisher = Arc::new(RecordingPublisher::new());
    let ports = Ports::new(telegram_builders(), CallMeter::new())
        .with_extra_smtp_root_ca_der(smtp.ca_der.clone());
    let (sup_tx, _sup_rx) = tokio::sync::mpsc::channel(4);
    let mut supervision = ports.start(CompanyStart {
        home: &fx.home,
        current: &fx.current,
        env: &fx.env,
        clock: fx.clock_fn(),
        publisher: Arc::clone(&publisher) as Arc<dyn ConversationPublisher>,
        supervise: sup_tx,
    })?;
    supervision.check();

    // 1. Wait for live Telegram poller to process Batch 1:
    //    only private `/start` is retained; edit, bot, supergroup, and channel updates start zero turns.
    let deadline = Instant::now() + Duration::from_secs(5);
    while publisher.messages().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let retained_1 = publisher.messages();
    assert_eq!(
        retained_1.len(),
        1,
        "expected ONLY /start (noise updates ignored); retained={retained_1:?}; tg requests={:?}",
        tg.requests()
    );
    assert_eq!(retained_1[0].incoming.sender, "777001");
    assert_eq!(
        retained_1[0].incoming.sender_display.as_deref(),
        Some("Mira")
    );
    assert_eq!(retained_1[0].incoming.text, "/start");

    // 2. Drive ConversationHandler with real Telegram connectors + real SMTP + fake jailed driver
    let driver = Arc::new(LongMarkdownJailedDriver {
        calls: AtomicUsize::new(0),
    });
    let activity = Arc::new(RecordingActivitySink::new());
    let visitor_deps = VisitorRuntimeDeps {
        driver: Arc::clone(&driver) as Arc<dyn ContainerDriver>,
        mcp_executor: Arc::new(EmptyMcp),
        activity_sink: Arc::clone(&activity) as Arc<dyn instrukt_runner::jailed::ActivitySink>,
        meter: CallMeter::new(),
        extra_smtp_root_ca_der: Some(Arc::new(smtp.ca_der.clone())),
        verification_base_url_override: None,
    };
    let handler = ConversationHandler::with_public_visitor_args(PublicVisitorHandlerArgs {
        home: fx.home.clone(),
        current: fx.current.clone(),
        connectors: fx.direct_connectors()?,
        env: fx.env.clone(),
        runtimes: Arc::new(RuntimeRegistry::default()),
        clock: fx.clock_fn(),
        visitor_deps,
    });

    // Deliver `/start` -> deterministic email wall posted, zero AI calls, anonymous identity + display preserved
    assert_eq!(
        deliver(&handler, &retained_1[0], fx.now()).await?,
        KeyedOutcome::Ack
    );
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);

    let store = HelpdeskStore::new(&fx.home);
    let cref = channel_ref_for(&fx.company, "telegram", "777001", "777001");
    let ch = load_channel(&store, &fx.company, "telegram", "777001", "777001")?
        .expect("visitor channel stored");
    assert_eq!(ch.sender_id, "777001");
    assert_eq!(ch.sender_display.as_deref(), Some("Mira"));
    assert_eq!(ch.state, VisitorChannelState::Greeted);

    // 3. Visitor submits email address through Telegram `getUpdates` (connector translates it!)
    update_queue.lock().unwrap().push_back(json!([
        {
            "update_id": 501,
            "message": {
                "message_id": 2,
                "date": now_sec + 10,
                "chat": {"id": 777001, "type": "private"},
                "from": {"id": 777001, "is_bot": false, "first_name": "Mira"},
                "text": "mira@example.test"
            }
        }
    ]));
    let deadline = Instant::now() + Duration::from_secs(5);
    while publisher.messages().len() < 2 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let retained_2 = publisher.messages();
    assert_eq!(
        retained_2.len(),
        2,
        "expected email submission via getUpdates"
    );
    assert_eq!(retained_2[1].incoming.sender, "777001");
    assert_eq!(
        deliver(&handler, &retained_2[1], fx.now()).await?,
        KeyedOutcome::Ack
    );
    let emails = smtp.messages();
    assert_eq!(emails.len(), 1, "expected verification email");
    let verify_path = extract_verify_path(&emails[0].1).expect("verification URL in email");
    let (verify_status, _, _) =
        handle_helpdesk_verify_request(&fx.home, "POST", &verify_path, fx.now());
    assert_eq!(verify_status, 200);
    let ch_verified = load_channel(&store, &fx.company, "telegram", "777001", "777001")?
        .expect("verified channel stored");
    assert_eq!(ch_verified.state, VisitorChannelState::Verified);
    assert_eq!(
        ch_verified.verified_email.as_deref(),
        Some("mira@example.test")
    );
    let challenge_id = ch_verified
        .opening_request_id
        .as_deref()
        .unwrap()
        .strip_prefix("verify:")
        .unwrap()
        .to_owned();

    // 4. Deliver verification-completed trigger -> jailed opening turn runs and posts split HTML pieces
    let msgs_before_turn = tg.sent_messages().len();
    let trigger_msg = InboundConversationMessage {
        company: fx.company.to_string(),
        incoming: Incoming {
            connector: "telegram".into(),
            conversation: "777001".into(),
            message: format!("verify:{challenge_id}"),
            sender: "777001".into(),
            sender_display: Some("Mira".into()),
            written_at: fx.now(),
            text: String::new(),
            is_direct: true,
            thread: None,
            attachments: Vec::new(),
            registration: None,
            reply_reference: None,
            edit: None,
            channel: None,
        },
        visitor_trigger: Some(VisitorTrigger::VerificationCompleted {
            channel_ref: cref.clone(),
            challenge_id,
        }),
    };
    assert_eq!(
        deliver(&handler, &trigger_msg, fx.now()).await?,
        KeyedOutcome::Ack
    );
    assert_eq!(driver.calls.load(Ordering::SeqCst), 1);

    let new_posts = &tg.sent_messages()[msgs_before_turn..];
    assert_eq!(
        new_posts.len(),
        2,
        "reply >4,096 chars must split into 2 ordered Telegram pieces: {new_posts:?}"
    );
    assert_eq!(new_posts[0]["parse_mode"], "HTML");
    assert!(
        new_posts[0]["text"]
            .as_str()
            .unwrap()
            .contains("<b>Welcome</b>")
    );

    // 5. Returning message arrives through Telegram `getUpdates` (connector translates stable numeric
    //    identity even if the user later changes or omits display metadata) -> passes straight into
    //    verified jailed turn without re-verifying!
    update_queue.lock().unwrap().push_back(json!([
        {
            "update_id": 502,
            "message": {
                "message_id": 3,
                "date": now_sec + 20,
                "chat": {"id": 777001, "type": "private"},
                "from": {"id": 777001, "is_bot": false, "first_name": "Mira"},
                "text": "Where is order 99?"
            }
        }
    ]));
    let deadline = Instant::now() + Duration::from_secs(5);
    while publisher.messages().len() < 3 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let retained_3 = publisher.messages();
    assert_eq!(
        retained_3.len(),
        3,
        "expected returning message via getUpdates"
    );
    assert_eq!(retained_3[2].incoming.sender, "777001");
    assert_eq!(
        retained_3[2].incoming.sender_display.as_deref(),
        Some("Mira")
    );
    assert_eq!(
        deliver(&handler, &retained_3[2], fx.now()).await?,
        KeyedOutcome::Ack
    );
    assert_eq!(driver.calls.load(Ordering::SeqCst), 2);
    // The shared visitor flow requests typing only for the verified live turn.
    let actions: Vec<Value> = tg
        .requests()
        .iter()
        .filter(|req| req.path.ends_with("/sendChatAction"))
        .map(|req| serde_json::from_str(&req.body))
        .collect::<Result<_, _>>()?;
    assert_eq!(actions, [json!({"chat_id": "777001", "action": "typing"})]);
    let last_post = tg.sent_messages().last().cloned().unwrap();
    assert!(
        last_post["text"]
            .as_str()
            .unwrap()
            .contains("<code>Where is order 99?</code>")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retain_pending_drops_expired_updates_with_anomaly_and_advances_to_fresh_updates()
-> TestResult {
    let smtp = LoopbackSmtp::start().await?;
    let now: Timestamp = "2026-12-21T10:00:00Z".parse()?;
    let expired_sec = (now - SignedDuration::from_hours(30)).as_second();
    let fresh_sec = (now - SignedDuration::from_mins(5)).as_second();

    let queue: Arc<Mutex<VecDeque<Value>>> = Arc::new(Mutex::new(VecDeque::from([json!([
        {
            "update_id": 800,
            "message": {
                "message_id": 1,
                "date": expired_sec,
                "chat": {"id": 888001, "type": "private"},
                "from": {"id": 888001, "is_bot": false, "first_name": "OldSender"},
                "text": "Stale message from 30h ago"
            }
        },
        {
            "update_id": 801,
            "message": {
                "message_id": 2,
                "date": fresh_sec,
                "chat": {"id": 888002, "type": "private"},
                "from": {"id": 888002, "is_bot": false, "first_name": "FreshSender"},
                "text": "Fresh message from 5m ago"
            }
        }
    ])])));
    let queue_bg = Arc::clone(&queue);

    let tg = FakeTelegramApi::start(Arc::new(move |req| {
        if req.path.ends_with("/getMe") {
            MockResp::json(
                200,
                json!({"ok": true, "result": {"id": 555000, "is_bot": true, "first_name": "AcmeBot"}}),
            )
        } else if req.path.ends_with("/getUpdates") {
            let batch = queue_bg
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| json!([]));
            MockResp::json(200, json!({"ok": true, "result": batch}))
        } else {
            MockResp::json(200, json!({"ok": true, "result": true}))
        }
    }))?;

    let fx = TelegramCompanyFixture::new(&tg.base_url, smtp.port, "public_visitors")?;
    let publisher = Arc::new(RecordingPublisher::new());
    let ports = Ports::new(telegram_builders(), CallMeter::new());
    let (sup_tx, _sup_rx) = tokio::sync::mpsc::channel(4);
    let mut supervision = ports.start(CompanyStart {
        home: &fx.home,
        current: &fx.current,
        env: &fx.env,
        clock: fx.clock_fn(),
        publisher: Arc::clone(&publisher) as Arc<dyn ConversationPublisher>,
        supervise: sup_tx,
    })?;
    supervision.check();

    let deadline = Instant::now() + Duration::from_secs(3);
    while publisher.messages().is_empty() && Instant::now() < deadline {
        supervision.check();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Only the fresh message (update 801) was published; expired update 800 was NOT answered
    let msgs = publisher.messages();
    let hosted = instrukt_company::conversations::status_at(&fx.home, fx.now(), None).ok();
    assert_eq!(
        msgs.len(),
        1,
        "expected 1 fresh message; tg requests={:?}; hosted={hosted:?}; env={:?}",
        tg.requests(),
        fx.env.get(API_URL_SETTING)
    );
    assert_eq!(msgs[0].incoming.conversation, "888002");
    assert_eq!(msgs[0].incoming.text, "Fresh message from 5m ago");

    // Verify next poll acknowledged past BOTH 800 and 801 (offset == 802)
    let poll_offsets: Vec<Option<i64>> = tg
        .requests()
        .into_iter()
        .filter(|r| r.path.ends_with("/getUpdates"))
        .filter_map(|r| serde_json::from_str::<Value>(&r.body).ok())
        .map(|v| v.get("offset").and_then(Value::as_i64))
        .collect();
    assert!(
        poll_offsets.contains(&Some(802)),
        "expected offset to advance to 802 past expired update: {poll_offsets:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helpdesk_reply_falls_back_to_email_only_on_explicit_closure_at_piece_zero() -> TestResult {
    let smtp = LoopbackSmtp::start().await?;
    let mode = Arc::new(Mutex::new("blocked_first".to_owned()));
    let mode_bg = Arc::clone(&mode);
    let send_count = Arc::new(AtomicUsize::new(0));
    let send_count_bg = Arc::clone(&send_count);

    let tg = FakeTelegramApi::start(Arc::new(move |req| {
        if req.path.ends_with("/sendMessage") {
            let n = send_count_bg.fetch_add(1, Ordering::SeqCst);
            let m = mode_bg.lock().unwrap().clone();
            match m.as_str() {
                "blocked_first" => MockResp::json(
                    403,
                    json!({"ok": false, "error_code": 403, "description": "Forbidden: bot was blocked by the user"}),
                ),
                "blocked_second" => {
                    if n == 0 {
                        MockResp::json(
                            200,
                            json!({"ok": true, "result": {"message_id": 10, "date": 1766311300, "chat": {"id": 999001, "type": "private"}}}),
                        )
                    } else {
                        MockResp::json(
                            403,
                            json!({"ok": false, "error_code": 403, "description": "Forbidden: bot was blocked by the user"}),
                        )
                    }
                }
                "generic_403" => MockResp::json(
                    403,
                    json!({"ok": false, "error_code": 403, "description": "Forbidden: bot can't initiate conversation with a user"}),
                ),
                _ => MockResp::json(
                    400,
                    json!({"ok": false, "error_code": 400, "description": "Bad Request: chat not found"}),
                ),
            }
        } else {
            MockResp::json(200, json!({"ok": true, "result": []}))
        }
    }))?;

    let fx = TelegramCompanyFixture::new(&tg.base_url, smtp.port, "public_visitors")?;
    let store = HelpdeskStore::new(&fx.home);
    let minted = mint_verification_token(
        &store,
        &VisitorChannelInput {
            company: &fx.company,
            connector: "telegram",
            conversation: "999001",
            sender_id: "999001",
            sender_display: Some("Blocked User"),
            reply_context_json: None,
        },
        "blocked@example.test",
        SignedDuration::from_mins(30),
        fx.now(),
    )?;
    let issued = match minted {
        MintVerificationOutcome::Issued(c) => c,
        MintVerificationOutcome::Throttled => panic!("unexpected throttle"),
    };
    let (verify_status, _, _) = handle_helpdesk_verify_request(
        &fx.home,
        "POST",
        &format!("{HELPDESK_VERIFY_PREFIX}{}", issued.raw_token),
        fx.now(),
    );
    assert_eq!(verify_status, 200);
    let channel_ref = channel_ref_for(&fx.company, "telegram", "999001", "999001");

    let builders = telegram_builders();
    let meter = CallMeter::new();
    let api_url = tg.base_url.clone();
    let env_lookup = move |k: &str| (k == API_URL_SETTING).then(|| api_url.clone());

    // Case 1: 403 blocked on piece 0 -> email fallback succeeds
    let receipt = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &fx.home,
        company: &fx.company,
        channel_ref: &channel_ref,
        text: "Your refund is complete.",
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &meter,
        now: fx.now(),
        extra_smtp_root_ca_der: Some(&smtp.ca_der),
    })?;
    assert_eq!(receipt.transport, HelpdeskReplyTransport::EmailFallback);
    assert_eq!(smtp.messages().len(), 1);
    assert_eq!(smtp.messages()[0].0, "blocked@example.test");

    // Case 2: piece 1 succeeds, piece 2 gets 403 blocked -> refused, NO second email!
    *mode.lock().unwrap() = "blocked_second".into();
    send_count.store(0, Ordering::SeqCst);
    let two_piece_text = format!("{}\n\n{}", "x".repeat(3_500), "y".repeat(3_500));
    let err = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &fx.home,
        company: &fx.company,
        channel_ref: &channel_ref,
        text: &two_piece_text,
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &meter,
        now: fx.now(),
        extra_smtp_root_ca_der: Some(&smtp.ca_der),
    })
    .unwrap_err();
    assert!(err.to_string().contains("after delivering 1 of 2 piece(s)"));
    assert_eq!(
        smtp.messages().len(),
        1,
        "must NOT email after partial delivery"
    );

    // Case 3: generic 403 -> refused, NO email fallback
    *mode.lock().unwrap() = "generic_403".into();
    let err_generic = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &fx.home,
        company: &fx.company,
        channel_ref: &channel_ref,
        text: "Another update.",
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &meter,
        now: fx.now(),
        extra_smtp_root_ca_der: Some(&smtp.ca_der),
    })
    .unwrap_err();
    assert!(
        err_generic
            .to_string()
            .contains("without window-closed/channel-closed")
    );
    assert_eq!(smtp.messages().len(), 1);

    // Case 4: 400 chat not found -> refused, NO email fallback
    *mode.lock().unwrap() = "chat_not_found".into();
    let _ = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &fx.home,
        company: &fx.company,
        channel_ref: &channel_ref,
        text: "Another update.",
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &meter,
        now: fx.now(),
        extra_smtp_root_ca_der: Some(&smtp.ca_der),
    })
    .unwrap_err();
    assert_eq!(smtp.messages().len(), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_only_admission_refuses_telegram_fail_closed_without_fetching_attachments()
-> TestResult {
    let smtp = LoopbackSmtp::start().await?;
    for admit_mode in ["members", "admins_only"] {
        let tg = FakeTelegramApi::start(Arc::new(|req| {
            if req.path.ends_with("/getMe") {
                MockResp::json(
                    200,
                    json!({"ok": true, "result": {"id": 555000, "is_bot": true, "first_name": "AcmeBot"}}),
                )
            } else if req.path.ends_with("/sendMessage") {
                MockResp::json(
                    200,
                    json!({"ok": true, "result": {"message_id": 77, "date": 1766311400, "chat": {"id": 6001, "type": "private"}}}),
                )
            } else {
                if req.path.ends_with("/getUpdates") && req.body.contains("\"timeout\":25") {
                    thread::sleep(Duration::from_millis(50));
                }
                MockResp::json(200, json!({"ok": true, "result": []}))
            }
        }))?;
        let fx = TelegramCompanyFixture::new(&tg.base_url, smtp.port, admit_mode)?;
        let ports = Ports::new(telegram_builders(), CallMeter::new());
        let (sup_tx, _sup_rx) = tokio::sync::mpsc::channel(4);
        let mut supervision = ports.start(CompanyStart {
            home: &fx.home,
            current: &fx.current,
            env: &fx.env,
            clock: fx.clock_fn(),
            publisher: Arc::new(RecordingPublisher::new()),
            supervise: sup_tx,
        })?;
        supervision.check();
        let handler = ports.conversation_handler(ConversationConsumerContext {
            home: fx.home.clone(),
            current: fx.current.clone(),
            env: fx.env.clone(),
            runtimes: RuntimeRegistry::default(),
            clock: fx.clock_fn(),
            session_attribution: None,
        })?;

        let msg = InboundConversationMessage {
            company: fx.company.to_string(),
            incoming: Incoming {
                connector: "telegram".into(),
                conversation: "6001".into(),
                message: "1".into(),
                sender: "6001".into(),
                sender_display: Some("External Visitor".into()),
                written_at: fx.now(),
                text: "Please inspect this file".into(),
                is_direct: true,
                thread: None,
                attachments: vec![Attachment {
                    id: "doc_u1".into(),
                    name: "secret.pdf".into(),
                    media_type: "application/pdf".into(),
                    size: Some(256),
                    locator: Some("file_id_should_not_be_fetched".into()),
                }],
                registration: None,
                reply_reference: None,
                edit: None,
                channel: None,
            },
            visitor_trigger: None,
        };
        // Wait briefly for `admit_connector` (`getMe`) to mark `telegram` ready
        let ready_deadline = Instant::now() + Duration::from_secs(3);
        while !tg.requests().iter().any(|r| r.path.ends_with("/getMe"))
            && Instant::now() < ready_deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;

        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            deliver(handler.as_ref(), &msg, fx.now()),
        )
        .await
        .expect("deliver timed out")?;
        assert_eq!(outcome, KeyedOutcome::Ack);

        // Fixed refusal posted to private chat; ZERO getFile or download calls made
        assert_eq!(
            tg.sent_messages().len(),
            1,
            "expected fixed refusal under admit={admit_mode}"
        );
        let get_file_calls = tg
            .requests()
            .into_iter()
            .filter(|r| r.path.contains("/getFile") || r.path.contains("/file/"))
            .count();
        assert_eq!(
            get_file_calls, 0,
            "refused sender must trigger ZERO attachment fetches under admit={admit_mode}"
        );
        drop(supervision);
    }
    Ok(())
}
