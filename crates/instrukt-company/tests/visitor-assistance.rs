//! Spec-bound integration tests for channel-neutral public visitor assistance
//! (`project/instrukt/spec/feature/company/visitor-assistance`, `UC-VA1`–`UC-VA6`).
//!
//! Exercises real `ConversationHandler`, real `state/helpdesk.db` v3, real
//! `handle_helpdesk_verify_request`, real `instrukt_company::mail` over live
//! loopback TLS SMTP, real `JailedRuntime` proxy/audit/failover, real hosted
//! `WebsiteConnector` (`Ports::start` + loopback HTTP/SSE + local NATS), and
//! real `send_helpdesk_reply` / `resume_automated_handling` / `status_at`.

use std::collections::BTreeMap;
use std::error::Error;
use std::io::Read as _;
use std::net::{TcpListener as StdTcpListener, TcpStream as StdTcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use instrukt_company::connector_host::Connectors;
use instrukt_company::conversations::{
    ConversationHandler, DAILY_CAP_REACHED_NOTICE, HelpdeskReplyRequest, HelpdeskReplyTransport,
    InboundConversationMessage, Ports, PublicVisitorHandlerArgs, VERIFICATION_EMAIL_SENT_NOTICE,
    VISITOR_UNAVAILABLE_NOTICE, VisitorRuntimeDeps, VisitorTrigger, send_helpdesk_reply, status_at,
};
use instrukt_company::website_chat::{WEBSITE_DECLARATION, WebsiteKind};
use instrukt_company::{KindBuildContext, RegisteredKind};
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CapturedSource, Connector, ConnectorError,
    ContextSelector, Declaration, Declared, DirectMessageError, DirectMessageReceipt, Field, Inbox,
    Incoming, Kind, Limits, Place, PostOrigin, RequestContext, ResolvedTarget, Rule,
    SecretResolver, TargetError, TargetKind, TargetSpec, Transport,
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
use instrukt_outside::CallMeter;
use instrukt_runner::consumers::{KeyedDelivery, KeyedHandler, KeyedOutcome};
use instrukt_runner::interfaces::{CompanyPorts, CompanyStart, ConversationPublisher};
use instrukt_runner::jailed::{
    AttemptCallbacks, AttemptFailure, AttemptResult, AttemptSpec, ContainerDriver,
    GatewayFailureKind, HelpdeskStore, JailedRuntime, McpToolCallRequest, McpToolExecutor,
    MintVerificationOutcome, OpeningTurnStatus, ProxyCallRequest, RecordingActivitySink,
    VisitorChannelInput, VisitorChannelState, channel_ref_for, emit_verification_completed,
    list_channels, load_channel, mint_verification_token, resume_automated_handling,
};
use instrukt_runner::runtime::RuntimeRegistry;
use instrukt_runner::webhooks::{
    HELPDESK_VERIFY_PREFIX, handle_helpdesk_verify_http, handle_helpdesk_verify_request,
};
use jiff::{SignedDuration, Timestamp};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

// ---------------------------------------------------------------------
// Connector declarations & in-memory channel fakes
// ---------------------------------------------------------------------

static SLACK_DECL: Declaration = Declaration {
    key: "slack",
    transport: Transport::Connection,
    message_chars: 4000,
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

static CHAT_A_DECL: Declaration = Declaration {
    key: "chat_a",
    transport: Transport::Connection,
    message_chars: 500,
    setup: "Public customer channel A fixture.",
    manifest: None,
    fields: &[Field {
        name: "channel_token",
        rule: Rule::SecretReference {
            required: true,
            source: "Channel A token",
        },
    }],
};

static CHAT_B_DECL: Declaration = Declaration {
    key: "chat_b",
    transport: Transport::Connection,
    message_chars: 500,
    setup: "Public customer channel B fixture.",
    manifest: None,
    fields: &[Field {
        name: "channel_token",
        rule: Rule::SecretReference {
            required: true,
            source: "Channel B token",
        },
    }],
};

static INSTALLED_DECLS: [&Declaration; 4] = [
    &SLACK_DECL,
    &CHAT_A_DECL,
    &CHAT_B_DECL,
    &WEBSITE_DECLARATION,
];

fn install_test_connectors() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| install_connector_declarations(&INSTALLED_DECLS));
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PostedMsg {
    connector: String,
    conversation: String,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectMsg {
    connector: String,
    recipient: String,
    text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NextAnswerMode {
    Ok,
    ReplyWindowExpired,
    ChannelClosed,
    TransientError,
    CloseAfterFirstPiece,
}

#[derive(Default)]
struct ChannelRecorder {
    posts: Mutex<Vec<PostedMsg>>,
    direct_messages: Mutex<Vec<DirectMsg>>,
    answer_mode: Mutex<BTreeMap<String, NextAnswerMode>>,
    piece_calls: Mutex<BTreeMap<String, usize>>,
}

impl ChannelRecorder {
    fn set_mode(&self, connector: &str, mode: NextAnswerMode) {
        self.answer_mode
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(connector.to_owned(), mode);
        self.piece_calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(connector.to_owned(), 0);
    }

    fn posts_for(&self, connector: &str) -> Vec<PostedMsg> {
        self.posts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|m| m.connector == connector)
            .cloned()
            .collect()
    }

    fn direct_messages_for(&self, connector: &str) -> Vec<DirectMsg> {
        self.direct_messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|m| m.connector == connector)
            .cloned()
            .collect()
    }
}

struct FakeChannelConnector {
    key: String,
    limit: usize,
    recorder: Arc<ChannelRecorder>,
}

#[async_trait]
impl Connector for FakeChannelConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: self.limit,
            working_refresh: Some(Duration::from_secs(60)),
        }
    }

    async fn listen(
        &self,
        _inbox: Arc<dyn Inbox>,
        _shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }

    async fn admit(&self, _sender: &str) -> Admission {
        Admission::NotOwn
    }

    async fn capture(
        &self,
        _conversation: &str,
        _message: &str,
        text: &str,
        _context: RequestContext<'_>,
        _selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        Ok(CapturedSource {
            display: None,
            fallback_label: None,
            text: text.to_owned(),
            selected_newest_first: Vec::new(),
            attachments: None,
        })
    }

    async fn answer(
        &self,
        conversation: &str,
        part: &str,
        _origin: Option<&PostOrigin>,
        _context: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        let mode = self
            .recorder
            .answer_mode
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&self.key)
            .copied()
            .unwrap_or(NextAnswerMode::Ok);
        let mut counts = self
            .recorder
            .piece_calls
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let count = counts.entry(self.key.clone()).or_insert(0);
        let current_idx = *count;
        *count += 1;
        drop(counts);

        match mode {
            NextAnswerMode::Ok => {}
            NextAnswerMode::ReplyWindowExpired => {
                return Err(AnswerError::reply_window_expired(
                    "24-hour customer service window expired",
                ));
            }
            NextAnswerMode::ChannelClosed => {
                return Err(AnswerError::channel_closed("visitor chat tab closed"));
            }
            NextAnswerMode::TransientError => {
                return Err(AnswerError::new("provider 503 rate limited"));
            }
            NextAnswerMode::CloseAfterFirstPiece if current_idx > 0 => {
                return Err(AnswerError::channel_closed("closed mid-delivery"));
            }
            NextAnswerMode::CloseAfterFirstPiece => {}
        }

        self.recorder
            .posts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(PostedMsg {
                connector: self.key.clone(),
                conversation: conversation.to_owned(),
                text: part.to_owned(),
            });
        Ok(AnswerReceipt {
            message_id: Some(format!("msg-{current_idx}")),
            posted_at: None,
        })
    }

    async fn turn_away(
        &self,
        _conversation: &str,
        _text: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }

    async fn unavailable_notice(
        &self,
        _conversation: &str,
        _member: &str,
        _text: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }

    fn place(&self, conversation: &str, message: &str) -> Place {
        Place(conversation.to_owned(), message.to_owned())
    }

    async fn status(
        &self,
        _place: &Place,
        _text: Option<&str>,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }

    async fn resolve_target(
        &self,
        spec: &TargetSpec,
        _context: RequestContext<'_>,
    ) -> Result<ResolvedTarget, TargetError> {
        match spec {
            TargetSpec::Email(addr) => Ok(ResolvedTarget {
                conversation: format!("dm:{addr}"),
                display: addr.clone(),
                kind: TargetKind::Direct {
                    recipient: addr.clone(),
                },
                reply_reference: None,
            }),
            TargetSpec::Channel(name) => Ok(ResolvedTarget {
                conversation: format!("chan:{name}"),
                display: format!("#{name}"),
                kind: TargetKind::Channel,
                reply_reference: None,
            }),
            TargetSpec::Conversation(id) => Ok(ResolvedTarget {
                conversation: id.clone(),
                display: id.clone(),
                kind: TargetKind::Channel,
                reply_reference: None,
            }),
        }
    }

    async fn direct_message(
        &self,
        recipient: &str,
        text: &str,
        _context: RequestContext<'_>,
    ) -> Result<DirectMessageReceipt, DirectMessageError> {
        self.recorder
            .direct_messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(DirectMsg {
                connector: self.key.clone(),
                recipient: recipient.to_owned(),
                text: text.to_owned(),
            });
        Ok(DirectMessageReceipt {
            channel: Some(format!("dm:{recipient}")),
            message_id: Some("dm-1".into()),
        })
    }
}

struct FakeConnectorsDir {
    recorder: Arc<ChannelRecorder>,
    clock: Arc<Mutex<Timestamp>>,
}

impl Connectors for FakeConnectorsDir {
    fn open(
        &self,
        admitted: &Admitted,
        company: &ProjectSlug,
        key: &str,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let declared = admitted
            .company(company)
            .and_then(|c| c.connectors.iter().find(|d| d.key == key))
            .ok_or_else(|| ConnectorError::new(format!("unknown connector {key}")))?;
        let limit = match declared.kind.as_str() {
            "slack" => 4000,
            _ => 500,
        };
        Ok(Box::new(FakeChannelConnector {
            key: key.to_owned(),
            limit,
            recorder: Arc::clone(&self.recorder),
        }))
    }

    fn ready(&self, _admitted: &Admitted, _company: &ProjectSlug, _key: &str) -> bool {
        true
    }

    fn now(&self) -> Timestamp {
        *self.clock.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct FakeKind {
    declaration: &'static Declaration,
    recorder: Arc<ChannelRecorder>,
}

impl Kind for FakeKind {
    fn declaration(&self) -> &'static Declaration {
        self.declaration
    }

    fn open(
        &self,
        _company: &str,
        connector: &str,
        _declared: &Declared,
        _secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        Ok(Box::new(FakeChannelConnector {
            key: connector.to_owned(),
            limit: self.declaration.message_chars,
            recorder: Arc::clone(&self.recorder),
        }))
    }
}

static ACTIVE_REPLY_RECORDER: OnceLock<Mutex<Option<Arc<ChannelRecorder>>>> = OnceLock::new();

fn build_fake_kind(decl: &'static Declaration) -> Result<Box<dyn Kind>, ConnectorError> {
    let rec = ACTIVE_REPLY_RECORDER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default();
    Ok(Box::new(FakeKind {
        declaration: decl,
        recorder: rec,
    }))
}

fn build_slack_kind(_: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    build_fake_kind(&SLACK_DECL)
}

fn build_chat_a_kind(_: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    build_fake_kind(&CHAT_A_DECL)
}

fn build_chat_b_kind(_: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    build_fake_kind(&CHAT_B_DECL)
}

fn registered_kinds(recorder: Arc<ChannelRecorder>) -> Vec<RegisteredKind> {
    *ACTIVE_REPLY_RECORDER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(recorder);
    vec![
        RegisteredKind {
            declaration: &SLACK_DECL,
            build: build_slack_kind,
        },
        RegisteredKind {
            declaration: &CHAT_A_DECL,
            build: build_chat_a_kind,
        },
        RegisteredKind {
            declaration: &CHAT_B_DECL,
            build: build_chat_b_kind,
        },
    ]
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

fn extract_verify_path_from_smtp_body(body: &str) -> Option<String> {
    // SMTP quoted-printable soft line breaks (`=\r\n` or `=\n`) may wrap URLs.
    let unfolded = body.replace("=\r\n", "").replace("=\n", "");
    let idx = unfolded.find(HELPDESK_VERIFY_PREFIX)?;
    let rest = &unfolded[idx..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
        .unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

// ---------------------------------------------------------------------
// Fake container driver & fake MCP customer lookup executor
// ---------------------------------------------------------------------

#[derive(Clone, Copy)]
enum FakeDriverBehavior {
    AnswerWithPublicDocs,
    CallHandOverAndReply,
    CallHandOverThenCrashProvider,
    FailContainerRuntime,
}

struct FakeJailedDriver {
    behavior: Mutex<FakeDriverBehavior>,
    calls: AtomicUsize,
    seen_prompts: Mutex<Vec<String>>,
    seen_inputs: Mutex<Vec<String>>,
}

impl FakeJailedDriver {
    fn new(behavior: FakeDriverBehavior) -> Self {
        Self {
            behavior: Mutex::new(behavior),
            calls: AtomicUsize::new(0),
            seen_prompts: Mutex::new(Vec::new()),
            seen_inputs: Mutex::new(Vec::new()),
        }
    }

    fn set_behavior(&self, b: FakeDriverBehavior) {
        *self.behavior.lock().unwrap_or_else(|e| e.into_inner()) = b;
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl ContainerDriver for FakeJailedDriver {
    fn run_attempt(
        &self,
        spec: &AttemptSpec<'_>,
        callbacks: &mut dyn AttemptCallbacks,
    ) -> Result<AttemptResult, AttemptFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.seen_prompts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(spec.system_prompt.to_owned());
        self.seen_inputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(spec.input.to_owned());

        let behavior = *self.behavior.lock().unwrap_or_else(|e| e.into_inner());
        match behavior {
            FakeDriverBehavior::AnswerWithPublicDocs => {
                let docs_resp = callbacks.on_tool_call(ProxyCallRequest {
                    kind: "docs".into(),
                    target: "index".into(),
                    arguments: json!({}),
                });
                // Also verify unlisted tool refusal is audited with verified_email.
                let _refused = callbacks.on_tool_call(ProxyCallRequest {
                    kind: "cli".into(),
                    target: "forbidden".into(),
                    arguments: json!({}),
                });
                Ok(AttemptResult {
                    container_id: "fake-ephemeral-1".into(),
                    reply_text: format!(
                        "Jailed reply to `{}` (docs_ok={})",
                        spec.input, docs_resp.ok
                    ),
                    streamed_any_text: false,
                })
            }
            FakeDriverBehavior::CallHandOverAndReply => {
                let ho = callbacks.on_tool_call(ProxyCallRequest {
                    kind: "cli".into(),
                    target: "helpdesk-hand-over".into(),
                    arguments: json!({ "reason": "Visitor asked for billing specialist" }),
                });
                assert!(ho.ok, "hand_over must be allowed");
                Ok(AttemptResult {
                    container_id: "fake-ephemeral-ho".into(),
                    reply_text: "I have handed this over to a human owner.".into(),
                    streamed_any_text: false,
                })
            }
            FakeDriverBehavior::CallHandOverThenCrashProvider => {
                let ho = callbacks.on_tool_call(ProxyCallRequest {
                    kind: "cli".into(),
                    target: "helpdesk-hand-over".into(),
                    arguments: json!({ "reason": "Post-handover provider crash probe" }),
                });
                assert!(ho.ok, "hand_over must be allowed");
                Err(AttemptFailure {
                    kind: GatewayFailureKind::ProviderError,
                    summary: "upstream connection reset after hand_over".into(),
                    streamed_any_text: false,
                    is_container_runtime: false,
                })
            }
            FakeDriverBehavior::FailContainerRuntime => Err(AttemptFailure {
                kind: GatewayFailureKind::ProviderError,
                summary: "ephemeral jail container image unavailable".into(),
                streamed_any_text: false,
                is_container_runtime: true,
            }),
        }
    }
}

struct FakeCustomerLookupMcp {
    records: BTreeMap<String, Value>,
    calls: AtomicUsize,
}

impl McpToolExecutor for FakeCustomerLookupMcp {
    fn call_customer_tool(&self, req: McpToolCallRequest<'_>) -> Result<Value, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let email = req
            .arguments
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if let Some(found) = self.records.get(&email) {
            Ok(found.clone())
        } else {
            Ok(json!({ "customers": [] }))
        }
    }
}

// ---------------------------------------------------------------------
// Test home & git repo fixture
// ---------------------------------------------------------------------

fn git_init_commit(dir: &Path) -> TestResult {
    if !dir.join(".git").exists() {
        instrukt_test_support::repo::git(dir, ["init", "--quiet", "--initial-branch=main"])?;
    }
    instrukt_test_support::repo::git(dir, ["add", "--all"])?;
    instrukt_test_support::repo::git(dir, ["commit", "--quiet", "-m", "commit fixture"])?;
    Ok(())
}

struct VisitorHarness {
    _tmp: tempfile::TempDir,
    home: Home,
    company: ProjectSlug,
    smtp: LoopbackSmtp,
    recorder: Arc<ChannelRecorder>,
    driver: Arc<FakeJailedDriver>,
    mcp: Arc<FakeCustomerLookupMcp>,
    activity: Arc<RecordingActivitySink>,
    clock: Arc<Mutex<Timestamp>>,
    current: Current,
    handler: ConversationHandler,
}

fn write_file_mkdir(path: &Path, bytes: &[u8]) -> TestResult {
    if let Some(parent) = path.parent() {
        fsx::create_dir_all(parent)?;
    }
    fsx::write(path, bytes)?;
    Ok(())
}

impl VisitorHarness {
    async fn new(
        company_yaml_body: impl FnOnce(u16) -> String,
        driver_behavior: FakeDriverBehavior,
        customers: BTreeMap<String, Value>,
        publish_procedure: bool,
    ) -> TestResult<Self> {
        install_test_connectors();
        let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(tmp.path().to_path_buf());
        fsx::create_dir_all(home.root())?;
        let smtp = LoopbackSmtp::start().await?;

        let global_yaml = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nnats:\n  local:\n    url: nats://127.0.0.1:4222\ningress:\n  url: https://in-acme.example.test\n"
        );
        write_file_mkdir(&home.global_config(), global_yaml.as_bytes())?;

        let company = ProjectSlug::parse("acme")?;
        let company_dir = home.company_dir(&company);
        fsx::create_dir_all(&company_dir)?;
        let public_faq_bytes = b"---\ndescription: Public FAQ.\nvisibility: public\n---\n\n# Public FAQ\n\nHours are 09:00-17:00 UTC.\n";
        let internal_bytes = b"---\ndescription: Internal pricing formula.\nvisibility: internal\n---\n\n# Internal\n\nSECRET_MARGIN_42.\n";
        write_file_mkdir(
            &company_dir.join("docs/project/concept/public-faq.md"),
            public_faq_bytes,
        )?;
        write_file_mkdir(
            &company_dir.join("docs/project/concept/internal-secret.md"),
            internal_bytes,
        )?;
        write_file_mkdir(
            &company_dir.join(COMPANY_DOCUMENT),
            company_yaml_body(smtp.port).as_bytes(),
        )?;
        git_init_commit(&company_dir)?;

        let secret_src = SecretSource::Company(company.clone());
        set_secret_in(&home, &secret_src, "SMTP_PASS", "smtp-secret-value")?;
        set_secret_in(&home, &secret_src, "JAIL_KEY_1", "sk-jail-1")?;
        set_secret_in(&home, &secret_src, "JAIL_KEY_2", "sk-jail-2")?;
        set_secret_in(&home, &secret_src, "SLACK_BOT", "xoxb-slack-token")?;
        set_secret_in(&home, &secret_src, "CHAT_A_TOK", "tok-a")?;
        set_secret_in(&home, &secret_src, "CHAT_B_TOK", "tok-b")?;
        set_secret_in(&home, &secret_src, "ERP_LOGIN", "Bearer erp-svc-token")?;

        // Publish docs into `home.docs_dir()` and write `state/index.yaml`.
        let faq_rel = PathBuf::from("project/company-acme/concept/public-faq.md");
        let internal_rel = PathBuf::from("project/company-acme/concept/internal-secret.md");
        write_file_mkdir(&home.docs_dir().join(&faq_rel), public_faq_bytes)?;
        write_file_mkdir(&home.docs_dir().join(&internal_rel), internal_bytes)?;

        let mut snippets = vec![
            IndexEntry {
                id: SnippetId::parse("company/procedure/assistance")?,
                scope: IndexScope::Global,
                domain: "company".into(),
                taxonomy: "procedure".into(),
                description: "Company member assistance.".into(),
                visibility: Some("local".into()),
                path: PathBuf::from("domain/company/procedure/assistance.md"),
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
                id: SnippetId::parse("project/company-acme/concept/public-faq")?,
                scope: IndexScope::Local,
                domain: "project".into(),
                taxonomy: "concept".into(),
                description: "Public FAQ.".into(),
                visibility: Some("public".into()),
                path: faq_rel,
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
                id: SnippetId::parse("project/company-acme/concept/internal-secret")?,
                scope: IndexScope::Local,
                domain: "project".into(),
                taxonomy: "concept".into(),
                description: "Internal pricing formula.".into(),
                visibility: Some("internal".into()),
                path: internal_rel,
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
        ];
        if publish_procedure {
            let proc_src = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../docs/domain/company/procedure/public-help-desk.md");
            let proc_rel = PathBuf::from("company/procedure/public-help-desk.md");
            write_file_mkdir(&home.docs_dir().join(&proc_rel), &std::fs::read(&proc_src)?)?;
            snippets.push(IndexEntry {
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
            });
        }
        let idx = GlobalIndex {
            schema_version: 4,
            snippets,
        };
        let idx_yaml = serde_yaml_ng::to_string(&idx)?;
        write_file_mkdir(&home.index_file(), idx_yaml.as_bytes())?;

        let loaded = Admitted::load(&home)?;
        let current = Current::new(loaded.generation);

        let clock = Arc::new(Mutex::new("2026-12-21T10:00:00Z".parse::<Timestamp>()?));
        let clock_fn: Arc<dyn Fn() -> Timestamp + Send + Sync> = {
            let c = Arc::clone(&clock);
            Arc::new(move || *c.lock().unwrap_or_else(|e| e.into_inner()))
        };

        let recorder = Arc::new(ChannelRecorder::default());
        let connectors: Arc<dyn Connectors> = Arc::new(FakeConnectorsDir {
            recorder: Arc::clone(&recorder),
            clock: Arc::clone(&clock),
        });
        let driver = Arc::new(FakeJailedDriver::new(driver_behavior));
        let mcp = Arc::new(FakeCustomerLookupMcp {
            records: customers,
            calls: AtomicUsize::new(0),
        });
        let activity = Arc::new(RecordingActivitySink::new());

        let visitor_deps = VisitorRuntimeDeps {
            driver: Arc::clone(&driver) as Arc<dyn ContainerDriver>,
            mcp_executor: Arc::clone(&mcp) as Arc<dyn McpToolExecutor>,
            activity_sink: Arc::clone(&activity) as Arc<dyn instrukt_runner::jailed::ActivitySink>,
            meter: CallMeter::new(),
            extra_smtp_root_ca_der: Some(Arc::new(smtp.ca_der.clone())),
            verification_base_url_override: None,
        };

        let handler = ConversationHandler::with_public_visitor_args(PublicVisitorHandlerArgs {
            home: home.clone(),
            current: current.clone(),
            connectors,
            env: Env::default(),
            runtimes: Arc::new(RuntimeRegistry::default()),
            clock: clock_fn,
            visitor_deps,
        });

        Ok(Self {
            _tmp: tmp,
            home,
            company,
            smtp,
            recorder,
            driver,
            mcp,
            activity,
            clock,
            current,
            handler,
        })
    }

    fn now(&self) -> Timestamp {
        *self.clock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn advance(&self, duration: SignedDuration) {
        let mut guard = self.clock.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(next) = guard.checked_add(duration) {
            *guard = next;
        }
    }

    async fn send_message(
        &self,
        connector: &str,
        conversation: &str,
        msg_id: &str,
        sender: &str,
        text: &str,
    ) -> KeyedOutcome {
        self.deliver(InboundConversationMessage {
            company: self.company.to_string(),
            incoming: Incoming {
                connector: connector.to_owned(),
                conversation: conversation.to_owned(),
                message: msg_id.to_owned(),
                sender: sender.to_owned(),
                sender_display: None,
                written_at: self.now(),
                text: text.to_owned(),
                is_direct: true,
                thread: None,
                attachments: Vec::new(),
                registration: None,
                reply_reference: None,
                edit: None,
                channel: None,
            },
            visitor_trigger: None,
        })
        .await
    }

    async fn trigger_verified(
        &self,
        connector: &str,
        conversation: &str,
        sender: &str,
        channel_ref: &str,
        challenge_id: &str,
    ) -> KeyedOutcome {
        self.deliver(InboundConversationMessage {
            company: self.company.to_string(),
            incoming: Incoming {
                connector: connector.to_owned(),
                conversation: conversation.to_owned(),
                message: format!("verify:{challenge_id}"),
                sender: sender.to_owned(),
                sender_display: None,
                written_at: self.now(),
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
                channel_ref: channel_ref.to_owned(),
                challenge_id: challenge_id.to_owned(),
            }),
        })
        .await
    }

    async fn deliver(&self, wire: InboundConversationMessage) -> KeyedOutcome {
        let payload = serde_json::to_vec(&wire).unwrap_or_default();
        assert!(!payload.is_empty(), "failed to serialize wire payload");
        let key = self.handler.key(&payload).unwrap_or_default();
        assert!(key.starts_with("visitor:acme:"), "got key {key}");
        let (_tx, rx) = watch::channel(false);
        self.handler
            .handle(
                KeyedDelivery {
                    payload,
                    sequence: 1,
                    delivered: 1,
                    published: self.now(),
                },
                rx,
            )
            .await
    }
}

fn standard_company_yaml(smtp_port: u16, extra_helpdesk: &str) -> String {
    format!(
        r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
connectors:
  slack:
    handle: "@office"
    admit: members
    bot_token: ${{SLACK_BOT}}
  chat_a:
    handle: "@support-a"
    admit: public_visitors
    channel_token: ${{CHAT_A_TOK}}
  chat_b:
    handle: "@support-b"
    admit: public_visitors
    channel_token: ${{CHAT_B_TOK}}
email:
  host: localhost
  port: {smtp_port}
  tls: implicit
  username: mailer@acme.test
  password: ${{SMTP_PASS}}
  from: support@acme.test
mcp:
  erpnext:
    url: https://erp.acme.test/mcp
    description: Acme ERPNext
    credential: erpnext
    login: ${{ERP_LOGIN}}
jailed_runtime:
  candidates:
    - provider: openrouter
      model: google/gemini-2.5-flash
      api_key: ${{JAIL_KEY_1}}
    - provider: anthropic
      model: claude-sonnet-4-5
      api_key: ${{JAIL_KEY_2}}
helpdesk:
  assistant_name: Acme Support
  owner_name: Alex
  quiet_window: 30m
  verification_ttl: 30m
  handover:
    connector: slack
    target: alex@acme.test
{extra_helpdesk}
"#
    )
}

// ---------------------------------------------------------------------
// UC-VA1: Deterministic zero-AI email wall, human request & quiet window
// ---------------------------------------------------------------------

// spec: project/instrukt/spec/feature/company/visitor-assistance UC-VA1
#[tokio::test]
async fn uc_va1_email_wall_greeting_human_handover_cooldown_and_zero_ai() -> TestResult {
    let h = VisitorHarness::new(
        |port| standard_company_yaml(port, "  daily_message_cap: 20"),
        FakeDriverBehavior::AnswerWithPublicDocs,
        BTreeMap::new(),
        true,
    )
    .await?;

    // 1. First contact -> standardized greeting, zero AI turns, zero state/instrukt.db writes.
    assert_eq!(
        h.send_message(
            "chat_a",
            "conv-1",
            "m1",
            "visitor-1",
            "Hi, what are your hours?"
        )
        .await,
        KeyedOutcome::Ack
    );
    assert_eq!(h.driver.call_count(), 0);
    assert!(!h.home.state_db_file().exists());
    let posts = h.recorder.posts_for("chat_a");
    assert_eq!(posts.len(), 1);
    assert!(posts[0].text.contains("Acme Support"));
    assert!(posts[0].text.contains("email"));
    assert!(posts[0].text.contains("human"));

    // Duplicate redelivery of m1 must be idempotent and MUST NOT escalate to human.
    assert_eq!(
        h.send_message(
            "chat_a",
            "conv-1",
            "m1",
            "visitor-1",
            "Hi, what are your hours?"
        )
        .await,
        KeyedOutcome::Ack
    );
    assert_eq!(h.recorder.posts_for("chat_a").len(), 1);
    assert_eq!(h.recorder.direct_messages_for("slack").len(), 0);

    // 2. Subsequent non-email message -> notify owner via Slack + visitor waiting notice.
    assert_eq!(
        h.send_message(
            "chat_a",
            "conv-1",
            "m2",
            "visitor-1",
            "I want a human first"
        )
        .await,
        KeyedOutcome::Ack
    );
    assert_eq!(h.driver.call_count(), 0);
    assert_eq!(h.recorder.direct_messages_for("slack").len(), 1);
    assert_eq!(
        h.recorder.direct_messages_for("slack")[0].recipient,
        "alex@acme.test"
    );
    let posts = h.recorder.posts_for("chat_a");
    assert_eq!(posts.len(), 2);
    assert!(posts[1].text.contains("Alex"));

    // 3. Another non-email message within quiet_window (30m) -> suppressed.
    h.advance(SignedDuration::from_mins(10));
    assert_eq!(
        h.send_message("chat_a", "conv-1", "m3", "visitor-1", "Anyone there?")
            .await,
        KeyedOutcome::Ack
    );
    assert_eq!(h.driver.call_count(), 0);
    assert_eq!(h.recorder.posts_for("chat_a").len(), 2);
    assert_eq!(h.recorder.direct_messages_for("slack").len(), 1);

    // 4. After quiet_window elapses -> re-notifies owner and replies again.
    h.advance(SignedDuration::from_mins(25));
    assert_eq!(
        h.send_message("chat_a", "conv-1", "m4", "visitor-1", "Still waiting")
            .await,
        KeyedOutcome::Ack
    );
    assert_eq!(h.driver.call_count(), 0);
    assert_eq!(h.recorder.posts_for("chat_a").len(), 3);
    assert_eq!(h.recorder.direct_messages_for("slack").len(), 2);
    Ok(())
}

// ---------------------------------------------------------------------
// UC-VA2: Verification link landing, customer lookup & per-channel links
// ---------------------------------------------------------------------

// spec: project/instrukt/spec/feature/company/visitor-assistance UC-VA2
#[tokio::test]
async fn uc_va2_verification_link_landing_customer_lookup_and_per_channel_independence()
-> TestResult {
    let mut customers = BTreeMap::new();
    customers.insert(
        "alice@customer.test".into(),
        json!({ "customer": { "customer_id": "CUST-42", "organization": "Wonderland BV" } }),
    );
    let h = VisitorHarness::new(
        |port| {
            standard_company_yaml(
                port,
                "  customer_lookup:\n    server: erpnext\n    tool: find_customer",
            )
        },
        FakeDriverBehavior::AnswerWithPublicDocs,
        customers,
        true,
    )
    .await?;

    // Greet -> ask for human -> then still submit email later (`UC-VA2`).
    h.send_message("chat_a", "conv-a", "m1", "v-alice", "When do you open?")
        .await;
    h.send_message("chat_a", "conv-a", "m2", "v-alice", "Talk to human please")
        .await;
    h.send_message(
        "chat_a",
        "conv-a",
        "m3",
        "v-alice",
        "Actually, Alice@Customer.Test",
    )
    .await;

    assert_eq!(h.driver.call_count(), 0);
    let emails = h.smtp.messages();
    assert_eq!(emails.len(), 1);
    assert_eq!(emails[0].0, "alice@customer.test");
    assert_eq!(
        h.recorder.posts_for("chat_a").last().unwrap().text,
        VERIFICATION_EMAIL_SENT_NOTICE
    );

    let verify_path = extract_verify_path_from_smtp_body(&emails[0].1)
        .expect("verification email must contain verify URL");
    let raw_token = verify_path.strip_prefix(HELPDESK_VERIFY_PREFIX).unwrap();

    // Verify raw token is NEVER stored on disk in state/helpdesk.db.
    let raw_db_bytes = std::fs::read(h.home.helpdesk_db_file())?;
    assert!(
        !raw_db_bytes
            .windows(raw_token.len())
            .any(|w| w == raw_token.as_bytes()),
        "raw verification token must never be stored in state/helpdesk.db"
    );

    // Passive HEAD request must NOT consume the token.
    let (head_status, head_headers, _) =
        handle_helpdesk_verify_request(&h.home, "HEAD", &verify_path, h.now());
    assert_eq!(head_status, 405);
    assert!(
        head_headers
            .iter()
            .any(|(k, v)| *k == "Cache-Control" && *v == "no-store")
    );

    // Invalid / malformed link fails closed on both GET and POST.
    let (bad_status, _, _) = handle_helpdesk_verify_request(
        &h.home,
        "GET",
        "/hooks/inbound/helpdesk/verify/not-valid",
        h.now(),
    );
    assert_eq!(bad_status, 400);

    // Automated GET prefetch (mail-security scanner such as Safe Links / Proofpoint / Mimecast)
    // renders a static confirmation form WITHOUT consuming the token, linking the channel,
    // echoing the token/email, or starting any AI turn!
    let (get_status, get_headers, get_body) =
        handle_helpdesk_verify_request(&h.home, "GET", &verify_path, h.now());
    assert_eq!(get_status, 200);
    assert!(
        get_headers
            .iter()
            .any(|(k, v)| *k == "Cache-Control" && *v == "no-store")
    );
    // Confirmation page MUST send `Referrer-Policy: same-origin` (NOT `no-referrer`)
    // so real browsers send the real tuple `Origin` on `<form method="POST">` under
    // WHATWG Fetch while still stripping `Referer` cross-origin.
    assert!(
        get_headers
            .iter()
            .any(|(k, v)| *k == "Referrer-Policy" && *v == "same-origin")
    );
    assert!(get_body.contains("<form method=\"POST\">"));
    assert!(!get_body.contains("alice@customer.test"));
    assert!(!get_body.contains(raw_token));
    let store = HelpdeskStore::new(&h.home);
    let ch_after_get = load_channel(&store, &h.company, "chat_a", "conv-a", "v-alice")?.unwrap();
    assert_eq!(
        ch_after_get.state,
        VisitorChannelState::AwaitingVerification
    );
    assert!(ch_after_get.verified_email.is_none());
    assert_eq!(h.driver.call_count(), 0);

    // Cross-site POST, mismatched Origin, or `Origin: null` (sandboxed iframe) fails closed (403)
    // without consuming the token.
    let (xsite_status, _, _) = handle_helpdesk_verify_http(
        &h.home,
        "POST",
        &verify_path,
        Some("https://evil.example.test"),
        Some("cross-site"),
        h.now(),
    );
    assert_eq!(xsite_status, 403);
    let (null_origin_status, _, _) =
        handle_helpdesk_verify_http(&h.home, "POST", &verify_path, Some("null"), None, h.now());
    assert_eq!(null_origin_status, 403);
    let (mismatch_origin_status, _, _) = handle_helpdesk_verify_http(
        &h.home,
        "POST",
        &verify_path,
        Some("https://evil.example.test"),
        None,
        h.now(),
    );
    assert_eq!(mismatch_origin_status, 403);
    let ch_after_xsite = load_channel(&store, &h.company, "chat_a", "conv-a", "v-alice")?.unwrap();
    assert_eq!(
        ch_after_xsite.state,
        VisitorChannelState::AwaitingVerification
    );

    // Deliberate same-origin POST confirmation consumes token atomically and returns
    // non-redirecting confirmation page.
    let (ok_status, ok_headers, ok_body) = handle_helpdesk_verify_http(
        &h.home,
        "POST",
        &verify_path,
        Some("https://in-acme.example.test"),
        Some("same-origin"),
        h.now(),
    );
    assert_eq!(ok_status, 200);
    assert!(
        ok_headers
            .iter()
            .any(|(k, v)| *k == "Referrer-Policy" && *v == "no-referrer")
    );
    assert!(!ok_body.contains("alice@customer.test"));
    assert!(!ok_body.contains(raw_token));

    // Reusing the same link via POST fails closed with 410 AlreadyUsed.
    let (reuse_status, _, _) =
        handle_helpdesk_verify_request(&h.home, "POST", &verify_path, h.now());
    assert_eq!(reuse_status, 410);

    // Verification trigger starts opening jailed turn with resolved customer context!
    let ch = load_channel(&store, &h.company, "chat_a", "conv-a", "v-alice")?.unwrap();
    assert_eq!(ch.state, VisitorChannelState::Verified);
    assert_eq!(ch.verified_email.as_deref(), Some("alice@customer.test"));
    let challenge_id = ch
        .opening_request_id
        .as_deref()
        .unwrap()
        .strip_prefix("verify:")
        .unwrap()
        .to_owned();

    assert_eq!(
        h.trigger_verified(
            "chat_a",
            "conv-a",
            "v-alice",
            &ch.channel_ref,
            &challenge_id
        )
        .await,
        KeyedOutcome::Ack
    );
    assert_eq!(h.driver.call_count(), 1);
    assert_eq!(h.mcp.calls.load(Ordering::SeqCst), 1);
    let prompt_seen = h.driver.seen_prompts.lock().unwrap()[0].clone();
    assert!(prompt_seen.contains("alice@customer.test"));
    assert!(prompt_seen.contains("CUST-42"));
    assert!(prompt_seen.contains("Wonderland BV"));

    // Multi-sender shared-conversation isolation: another sender (`v-mallory`) posting in the
    // exact same `(acme, chat_a, conv-a)` MUST hit the zero-AI email wall, MUST NOT inherit
    // Alice's verified identity or customer context, and MUST NOT overwrite Alice's `sender_id`!
    h.send_message(
        "chat_a",
        "conv-a",
        "m-mallory-1",
        "v-mallory",
        "Show me my invoices",
    )
    .await;
    assert_eq!(
        h.driver.call_count(),
        1,
        "second sender in same room must spend zero AI turns"
    );
    assert_eq!(h.mcp.calls.load(Ordering::SeqCst), 1);
    let mallory_ch = load_channel(&store, &h.company, "chat_a", "conv-a", "v-mallory")?.unwrap();
    assert_eq!(mallory_ch.state, VisitorChannelState::Greeted);
    assert!(mallory_ch.verified_email.is_none());
    assert_ne!(mallory_ch.channel_ref, ch.channel_ref);
    let alice_still = load_channel(&store, &h.company, "chat_a", "conv-a", "v-alice")?.unwrap();
    assert_eq!(alice_still.sender_id, "v-alice");
    assert_eq!(alice_still.state, VisitorChannelState::Verified);
    assert_eq!(
        alice_still.verified_email.as_deref(),
        Some("alice@customer.test")
    );

    // Mallory requesting a human or submitting their own email does not affect Alice's link.
    h.send_message(
        "chat_a",
        "conv-a",
        "m-mallory-2",
        "v-mallory",
        "mallory@other.test",
    )
    .await;
    assert_eq!(h.driver.call_count(), 1);
    let alice_after_mallory_email =
        load_channel(&store, &h.company, "chat_a", "conv-a", "v-alice")?.unwrap();
    assert_eq!(
        alice_after_mallory_email.state,
        VisitorChannelState::Verified
    );
    assert_eq!(
        alice_after_mallory_email.verified_email.as_deref(),
        Some("alice@customer.test")
    );
    // Alice's follow-up still executes verified as Alice.
    h.send_message(
        "chat_a",
        "conv-a",
        "m-alice-2",
        "v-alice",
        "And my renewal date?",
    )
    .await;
    assert_eq!(h.driver.call_count(), 2);

    // Same email on a second channel (chat_b) requires its own verification click!
    h.send_message("chat_b", "conv-b", "b1", "v-alice-b", "alice@customer.test")
        .await;
    assert_eq!(h.driver.call_count(), 2); // zero AI on chat_b before its own click
    assert_eq!(h.smtp.messages().len(), 3);

    // Expired link on chat_b fails closed without linking chat_b.
    let verify_path_b = extract_verify_path_from_smtp_body(&h.smtp.messages()[2].1).unwrap();
    h.advance(SignedDuration::from_mins(35));
    let (exp_status, _, _) =
        handle_helpdesk_verify_request(&h.home, "POST", &verify_path_b, h.now());
    assert_eq!(exp_status, 400);
    let ch_b = load_channel(&store, &h.company, "chat_b", "conv-b", "v-alice-b")?.unwrap();
    assert_eq!(ch_b.state, VisitorChannelState::AwaitingVerification);
    assert!(ch_b.verified_email.is_none());
    Ok(())
}

// ---------------------------------------------------------------------
// UC-VA3: Verified follow-up under verified identity (no customer match)
// ---------------------------------------------------------------------

// spec: project/instrukt/spec/feature/company/visitor-assistance UC-VA3
#[tokio::test]
async fn uc_va3_verified_followup_bypasses_wall_and_preserves_unmatched_email_audit_and_gdpr()
-> TestResult {
    let h = VisitorHarness::new(
        |port| standard_company_yaml(port, ""),
        FakeDriverBehavior::AnswerWithPublicDocs,
        BTreeMap::new(), // no customer match!
        true,
    )
    .await?;

    // Verify visitor with no customer record.
    h.send_message("chat_a", "conv-u", "m1", "v-bob", "bob@visitor.test")
        .await;
    let path = extract_verify_path_from_smtp_body(&h.smtp.messages()[0].1).unwrap();
    let (st, _, _) = handle_helpdesk_verify_request(&h.home, "POST", &path, h.now());
    assert_eq!(st, 200);

    // Regression: when a pending opening jailed turn fails on a follow-up
    // message, deliver a SINGLE unavailability notice and keep
    // `opening_turn_status == Pending` (never mark completed or run a second
    // doomed turn for the same inbound message).
    h.driver
        .set_behavior(FakeDriverBehavior::FailContainerRuntime);
    let posts_before_fail = h.recorder.posts_for("chat_a").len();
    assert_eq!(
        h.send_message(
            "chat_a",
            "conv-u",
            "m2-fail",
            "v-bob",
            "Are you available right now?"
        )
        .await,
        KeyedOutcome::Ack
    );
    assert_eq!(h.driver.call_count(), 1);
    let posts_after_fail = h.recorder.posts_for("chat_a");
    assert_eq!(
        posts_after_fail.len(),
        posts_before_fail + 1,
        "failed pending opening turn must send exactly ONE unavailability notice"
    );
    assert_eq!(
        posts_after_fail.last().unwrap().text,
        VISITOR_UNAVAILABLE_NOTICE
    );
    let ch_still_pending = load_channel(
        &HelpdeskStore::new(&h.home),
        &h.company,
        "chat_a",
        "conv-u",
        "v-bob",
    )?
    .unwrap();
    assert_eq!(
        ch_still_pending.opening_turn_status,
        OpeningTurnStatus::Pending
    );

    // Once the jailed runtime recovers, the next message completes the pending
    // opening turn AND answers the follow-up cleanly.
    h.driver
        .set_behavior(FakeDriverBehavior::AnswerWithPublicDocs);

    // Follow-up message bypasses email wall directly into jailed procedure!
    // (Also exercises concurrent follow-up arriving while opening turn is still pending.)
    assert_eq!(
        h.send_message(
            "chat_a",
            "conv-u",
            "m2",
            "v-bob",
            "What are your support hours?"
        )
        .await,
        KeyedOutcome::Ack
    );
    let ch_after_recover = load_channel(
        &HelpdeskStore::new(&h.home),
        &h.company,
        "chat_a",
        "conv-u",
        "v-bob",
    )?
    .unwrap();
    assert_eq!(
        ch_after_recover.opening_turn_status,
        OpeningTurnStatus::Completed
    );
    // 1 failed opening + 1 recovered opening + 1 follow-up ran cleanly.
    assert_eq!(h.driver.call_count(), 3);
    let last_post = h.recorder.posts_for("chat_a").last().unwrap().text.clone();
    assert!(last_post.contains("What are your support hours?"));
    assert!(last_post.contains("docs_ok=true"));
    assert!(
        !h.activity.snapshot().is_empty(),
        "jailed turns must emit live activity frames"
    );

    // Verify consistent verified_email across conversations, turns, allowed + refused steps,
    // and full GDPR export + erase without touching state/instrukt.db.
    let runtime = JailedRuntime::new(h.home.clone(), Env::default());
    let export = runtime.export_by_email(&h.company, "BOB@VISITOR.TEST")?;
    assert_eq!(export.conversations.len(), 1);
    assert_eq!(
        export.conversations[0].verified_email.as_deref(),
        Some("bob@visitor.test")
    );
    assert_eq!(export.turns.len(), 2);
    assert!(export.steps.len() >= 4); // allowed docs:index + refused cli:forbidden per turn
    assert!(
        export
            .steps
            .iter()
            .all(|s| s.verified_email.as_deref() == Some("bob@visitor.test"))
    );
    assert_eq!(export.channels.len(), 1);
    assert_eq!(export.daily_usage.len(), 1);
    assert!(!h.home.state_db_file().exists());

    let erase = runtime.erase_by_email(&h.company, "bob@visitor.test")?;
    assert_eq!(erase.conversations_deleted, 1);
    assert_eq!(erase.channels_deleted, 1);
    assert_eq!(erase.daily_usage_deleted, 1);
    assert!(erase.vacuumed);
    let after = runtime.export_by_email(&h.company, "bob@visitor.test")?;
    assert!(after.conversations.is_empty());
    assert!(after.channels.is_empty());
    assert!(after.daily_usage.is_empty());
    Ok(())
}

// ---------------------------------------------------------------------
// UC-VA4: Cross-channel daily per-person AI cap & UTC day reset
// ---------------------------------------------------------------------

// spec: project/instrukt/spec/feature/company/visitor-assistance UC-VA4
#[tokio::test]
async fn uc_va4_cross_channel_daily_per_person_cap_and_utc_day_reset() -> TestResult {
    let h = VisitorHarness::new(
        |port| standard_company_yaml(port, "  daily_message_cap: 2"),
        FakeDriverBehavior::AnswerWithPublicDocs,
        BTreeMap::new(),
        true,
    )
    .await?;

    // Verify the same person on BOTH chat_a and chat_b.
    h.send_message("chat_a", "c-a", "a0", "v1", "carol@example.test")
        .await;
    let p_a = extract_verify_path_from_smtp_body(&h.smtp.messages()[0].1).unwrap();
    assert_eq!(
        handle_helpdesk_verify_request(&h.home, "POST", &p_a, h.now()).0,
        200
    );

    h.send_message("chat_b", "c-b", "b0", "v2", "carol@example.test")
        .await;
    let p_b = extract_verify_path_from_smtp_body(&h.smtp.messages()[1].1).unwrap();
    assert_eq!(
        handle_helpdesk_verify_request(&h.home, "POST", &p_b, h.now()).0,
        200
    );

    // Consume daily allowance: 1 opening turn on chat_a + 1 opening turn on chat_b = 2/2.
    let store = HelpdeskStore::new(&h.home);
    let ch_a = load_channel(&store, &h.company, "chat_a", "c-a", "v1")?.unwrap();
    let ch_b = load_channel(&store, &h.company, "chat_b", "c-b", "v2")?.unwrap();
    let cid_a = ch_a
        .opening_request_id
        .as_deref()
        .unwrap()
        .strip_prefix("verify:")
        .unwrap();
    let cid_b = ch_b
        .opening_request_id
        .as_deref()
        .unwrap()
        .strip_prefix("verify:")
        .unwrap();

    h.trigger_verified("chat_a", "c-a", "v1", &ch_a.channel_ref, cid_a)
        .await;
    h.trigger_verified("chat_b", "c-b", "v2", &ch_b.channel_ref, cid_b)
        .await;
    assert_eq!(h.driver.call_count(), 2);

    // 3rd message on chat_a AND 4th message on chat_b on the same UTC day -> zero AI turns!
    h.send_message("chat_a", "c-a", "a1", "v1", "One more question")
        .await;
    h.send_message("chat_b", "c-b", "b1", "v2", "Trying another channel")
        .await;
    assert_eq!(h.driver.call_count(), 2);
    assert_eq!(
        h.recorder.posts_for("chat_a").last().unwrap().text,
        DAILY_CAP_REACHED_NOTICE
    );
    assert_eq!(
        h.recorder.posts_for("chat_b").last().unwrap().text,
        DAILY_CAP_REACHED_NOTICE
    );

    // Advance to next UTC day -> automated jailed assistance resumes normally!
    h.advance(SignedDuration::from_hours(24));
    h.send_message("chat_a", "c-a", "a2", "v1", "Next day question")
        .await;
    assert_eq!(h.driver.call_count(), 3);
    assert!(
        h.recorder
            .posts_for("chat_a")
            .last()
            .unwrap()
            .text
            .contains("Next day question")
    );
    Ok(())
}

// ---------------------------------------------------------------------
// UC-VA5: Hand-over, owner routing, reply-back email fallback & AI resume
// ---------------------------------------------------------------------

// spec: project/instrukt/spec/feature/company/visitor-assistance UC-VA5
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uc_va5_handover_owner_routing_reply_email_fallback_and_ai_resume() -> TestResult {
    let h = VisitorHarness::new(
        |port| standard_company_yaml(port, ""),
        FakeDriverBehavior::CallHandOverThenCrashProvider,
        BTreeMap::new(),
        true,
    )
    .await?;

    // Verify visitor on chat_a.
    h.send_message("chat_a", "conv-ho", "m0", "v-dan", "dan@example.test")
        .await;
    let path = extract_verify_path_from_smtp_body(&h.smtp.messages()[0].1).unwrap();
    assert_eq!(
        handle_helpdesk_verify_request(&h.home, "POST", &path, h.now()).0,
        200
    );

    let store = HelpdeskStore::new(&h.home);
    let ch = load_channel(&store, &h.company, "chat_a", "conv-ho", "v-dan")?.unwrap();
    let cid = ch
        .opening_request_id
        .as_deref()
        .unwrap()
        .strip_prefix("verify:")
        .unwrap();

    // Opening turn calls `helpdesk: hand_over` then crashes provider #1:
    // MUST stop failover (call_count == 1, NOT 2!), transition to `handed_over`,
    // and notify owner on internal Slack ONCE.
    h.trigger_verified("chat_a", "conv-ho", "v-dan", &ch.channel_ref, cid)
        .await;
    assert_eq!(h.driver.call_count(), 1);
    assert_eq!(h.recorder.direct_messages_for("slack").len(), 1);
    let ch = load_channel(&store, &h.company, "chat_a", "conv-ho", "v-dan")?.unwrap();
    assert_eq!(ch.state, VisitorChannelState::HandedOver);

    // Subsequent visitor message while handed over -> zero AI turns!
    // Inside quiet_window -> no duplicate alert; after quiet_window -> alert fires.
    h.send_message("chat_a", "conv-ho", "m1", "v-dan", "Hello again")
        .await;
    assert_eq!(h.driver.call_count(), 1);
    assert_eq!(h.recorder.direct_messages_for("slack").len(), 1);

    h.advance(SignedDuration::from_mins(35));
    h.send_message(
        "chat_a",
        "conv-ho",
        "m2",
        "v-dan",
        "Still need billing help",
    )
    .await;
    assert_eq!(h.driver.call_count(), 1);
    assert_eq!(h.recorder.direct_messages_for("slack").len(), 2);

    // Operator reply on open channel -> delivers directly via channel, stays handed over.
    let builders = registered_kinds(Arc::clone(&h.recorder));
    let env_lookup = |_: &str| None;
    let meter = CallMeter::new();
    let receipt = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &h.home,
        company: &h.company,
        channel_ref: &ch.channel_ref,
        text: "Hi Dan, Alex here — checking your invoice now.",
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &meter,
        now: h.now(),
        extra_smtp_root_ca_der: Some(&h.smtp.ca_der),
    })?;
    assert_eq!(receipt.transport, HelpdeskReplyTransport::Channel);

    // Operator reply when channel returns transient error -> refuses WITHOUT emailing!
    let emails_before = h.smtp.messages().len();
    h.recorder
        .set_mode("chat_a", NextAnswerMode::TransientError);
    assert!(
        send_helpdesk_reply(HelpdeskReplyRequest {
            home: &h.home,
            company: &h.company,
            channel_ref: &ch.channel_ref,
            text: "Should not email on transient error",
            builders: &builders,
            env_lookup: &env_lookup,
            meter: &meter,
            now: h.now(),
            extra_smtp_root_ca_der: Some(&h.smtp.ca_der),
        })
        .is_err()
    );
    assert_eq!(h.smtp.messages().len(), emails_before);

    // Operator reply when channel closes mid-multi-piece delivery -> refuses WITHOUT emailing!
    h.recorder
        .set_mode("chat_a", NextAnswerMode::CloseAfterFirstPiece);
    let long_reply = "A".repeat(600); // > 500 char limit of chat_a -> 2 pieces
    assert!(
        send_helpdesk_reply(HelpdeskReplyRequest {
            home: &h.home,
            company: &h.company,
            channel_ref: &ch.channel_ref,
            text: &long_reply,
            builders: &builders,
            env_lookup: &env_lookup,
            meter: &meter,
            now: h.now(),
            extra_smtp_root_ca_der: Some(&h.smtp.ca_der),
        })
        .is_err()
    );
    assert_eq!(h.smtp.messages().len(), emails_before);

    // Operator reply when channel reports ReplyWindowExpired -> falls back to verified email!
    h.recorder
        .set_mode("chat_a", NextAnswerMode::ReplyWindowExpired);
    let fallback_receipt = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &h.home,
        company: &h.company,
        channel_ref: &ch.channel_ref,
        text: "Your invoice is updated!",
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &meter,
        now: h.now(),
        extra_smtp_root_ca_der: Some(&h.smtp.ca_der),
    })?;
    assert_eq!(
        fallback_receipt.transport,
        HelpdeskReplyTransport::EmailFallback
    );
    assert_eq!(h.smtp.messages().len(), emails_before + 1);
    assert_eq!(h.smtp.messages().last().unwrap().0, "dan@example.test");

    // Closed channel on an UNVERIFIED visitor refuses without emailing!
    h.recorder.set_mode("chat_a", NextAnswerMode::Ok);
    h.send_message("chat_a", "conv-unver", "u1", "v-stranger", "Hi there")
        .await;
    let unver = load_channel(&store, &h.company, "chat_a", "conv-unver", "v-stranger")?.unwrap();
    h.recorder.set_mode("chat_a", NextAnswerMode::ChannelClosed);
    let emails_before_unver = h.smtp.messages().len();
    assert!(
        send_helpdesk_reply(HelpdeskReplyRequest {
            home: &h.home,
            company: &h.company,
            channel_ref: &unver.channel_ref,
            text: "Trying to reply to unverified",
            builders: &builders,
            env_lookup: &env_lookup,
            meter: &meter,
            now: h.now(),
            extra_smtp_root_ca_der: Some(&h.smtp.ca_der),
        })
        .is_err()
    );
    assert_eq!(h.smtp.messages().len(), emails_before_unver);

    // Erase never-verified channel by opaque channel_ref!
    let runtime = JailedRuntime::new(h.home.clone(), Env::default());
    let ch_erase = runtime.erase_by_channel(&h.company, &unver.channel_ref)?;
    assert_eq!(ch_erase.channels_deleted, 1);
    assert!(
        list_channels(&store, &h.company)?
            .iter()
            .all(|c| c.channel_ref != unver.channel_ref)
    );

    // Resume automated AI handling -> verified visitor's next message returns to jailed assistant!
    h.recorder.set_mode("chat_a", NextAnswerMode::Ok);
    h.driver
        .set_behavior(FakeDriverBehavior::AnswerWithPublicDocs);
    let resumed = resume_automated_handling(
        &store,
        &h.company,
        &ch.channel_ref,
        Default::default(),
        h.now(),
    )?
    .unwrap();
    assert_eq!(resumed.state, VisitorChannelState::Verified);

    h.send_message(
        "chat_a",
        "conv-ho",
        "m3",
        "v-dan",
        "Thanks, one quick question",
    )
    .await;
    assert_eq!(h.driver.call_count(), 2);
    assert!(
        h.recorder
            .posts_for("chat_a")
            .last()
            .unwrap()
            .text
            .contains("Thanks, one quick question")
    );

    // Also verify email-only owner handover when no internal messaging platform is configured!
    let h_mail_only = VisitorHarness::new(
        |port| {
            format!(
                r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
connectors:
  chat_a:
    handle: "@support-a"
    admit: public_visitors
    channel_token: ${{CHAT_A_TOK}}
email:
  host: localhost
  port: {port}
  tls: implicit
  username: mailer@acme.test
  password: ${{SMTP_PASS}}
  from: support@acme.test
jailed_runtime:
  candidates:
    - provider: openrouter
      model: google/gemini-2.5-flash
      api_key: ${{JAIL_KEY_1}}
helpdesk:
  handover:
    email: owner@acme.test
"#
            )
        },
        FakeDriverBehavior::CallHandOverAndReply,
        BTreeMap::new(),
        true,
    )
    .await?;
    h_mail_only
        .send_message("chat_a", "cm1", "m1", "v1", "Hi")
        .await;
    h_mail_only
        .send_message("chat_a", "cm1", "m2", "v1", "Human please")
        .await;
    let owner_emails = h_mail_only.smtp.messages();
    assert_eq!(owner_emails.len(), 1);
    assert_eq!(owner_emails[0].0, "owner@acme.test");
    Ok(())
}

// ---------------------------------------------------------------------
// UC-VA6: Fail-closed prerequisites & live-reload isolation
// ---------------------------------------------------------------------

// spec: project/instrukt/spec/feature/company/visitor-assistance UC-VA6
#[tokio::test]
async fn uc_va6_fail_closed_prerequisites_and_live_reload_isolation() -> TestResult {
    let h = VisitorHarness::new(
        |port| standard_company_yaml(port, ""),
        FakeDriverBehavior::AnswerWithPublicDocs,
        BTreeMap::new(),
        true,
    )
    .await?;

    // Start healthy: both internal slack and public chat_a are admitted with zero visitor findings.
    let initial = h.current.get();
    let acme_before = initial.company(&h.company).unwrap();
    assert!(acme_before.jailed_runtime.is_some());
    assert!(acme_before.visitor_findings.is_empty());

    // Break `jailed_runtime` on live reload while keeping internal `slack` intact!
    let broken_yaml = format!(
        r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
connectors:
  slack:
    handle: "@office"
    admit: members
    bot_token: ${{SLACK_BOT}}
  chat_a:
    handle: "@support-a"
    admit: public_visitors
    channel_token: ${{CHAT_A_TOK}}
email:
  host: localhost
  port: {}
  tls: implicit
  username: mailer@acme.test
  password: ${{SMTP_PASS}}
  from: support@acme.test
"#,
        h.smtp.port
    );
    let company_dir = h.home.company_dir(&h.company);
    fsx::write(company_dir.join(COMPANY_DOCUMENT), broken_yaml.as_bytes())?;
    git_init_commit(&company_dir)?;

    let reloaded = Admitted::load(&h.home)?;
    // Reload MUST succeed with a replaceable generation so the stale healthy
    // generation is replaced and sibling internal `slack` stays operational!
    let acme_after = reloaded.generation.company(&h.company).unwrap();
    assert!(acme_after.connectors.iter().any(|c| c.key == "slack"));
    assert!(acme_after.jailed_runtime.is_none());
    assert!(
        acme_after
            .visitor_findings
            .get("chat_a")
            .is_some_and(|f| !f.is_empty())
    );
    let _ = h.current.offer(reloaded);

    // Operator status surfaces the missing prerequisite without disclosing secrets.
    let admitted = instrukt_core::config::Admitted::load(&h.home)?.generation;
    let st = status_at(&h.home, h.now(), Some(&admitted))?;
    let chat_a_status = st
        .connectors
        .iter()
        .find(|c| c.company == "acme" && c.connector == "chat_a")
        .unwrap();
    let status_json = serde_json::to_string(&chat_a_status)?;
    assert!(status_json.contains("jailed_runtime"));
    assert!(!status_json.contains("smtp-secret-value"));
    assert!(!status_json.contains("sk-jail-1"));

    // External visitor receives ONLY the calm non-disclosing unavailability notice;
    // zero AI turns run and zero unjailed sessions / state/instrukt.db rows are created.
    assert_eq!(
        h.send_message("chat_a", "conv-fail", "m1", "v-ext", "Help me please")
            .await,
        KeyedOutcome::Ack
    );
    assert_eq!(h.driver.call_count(), 0);
    assert!(!h.home.state_db_file().exists());
    let posts = h.recorder.posts_for("chat_a");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].text, VISITOR_UNAVAILABLE_NOTICE);
    Ok(())
}

// =====================================================================
// Hosted Website Connector Integration: live SSE verification + late-reply
// email fallback preserving sender and company isolation (SC-2, SC-6,
// UC-VA2, UC-VA5)
// =====================================================================

fn find_nats_server() -> TestResult<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join("nats-server");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let base = PathBuf::from(home).join(".instrukt/state/nats/bin");
        if let Ok(entries) = std::fs::read_dir(&base) {
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            for dir in dirs.into_iter().rev() {
                let candidate = dir.join("nats-server");
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    Err("nats-server binary not found on PATH or under ~/.instrukt/state/nats/bin".into())
}

struct DisposableNats {
    url: String,
    child: Child,
    _dir: tempfile::TempDir,
}

impl Drop for DisposableNats {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_local_nats(nkey_pub: &str) -> TestResult<DisposableNats> {
    let bin = find_nats_server()?;
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-va-nats-"))?;
    let js_dir = dir.path().join("js");
    fsx::create_dir_all(&js_dir)?;
    let port = StdTcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let conf_path = dir.path().join("nats.conf");
    let escaped_js = js_dir
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    fsx::write(
        &conf_path,
        format!(
            "host: \"127.0.0.1\"\nport: {port}\njetstream {{\n  store_dir: \"{escaped_js}\"\n}}\nauthorization {{\n  users: [\n    {{ nkey: \"{nkey_pub}\" }}\n  ]\n}}\n"
        ),
    )?;
    let mut child = Command::new(&bin)
        .args(["-c", &conf_path.display().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("nats-server exited prematurely: {status}").into());
        }
        if let Ok(mut stream) = StdTcpStream::connect(("127.0.0.1", port)) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut banner = [0u8; 4];
            if stream.read_exact(&mut banner).is_ok() && &banner == b"INFO" {
                return Ok(DisposableNats {
                    url: format!("nats://127.0.0.1:{port}"),
                    child,
                    _dir: dir,
                });
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err("timed out waiting for nats-server".into())
}

struct RecordingPublisher {
    published: Mutex<Vec<(String, Vec<u8>)>>,
}

impl RecordingPublisher {
    fn new() -> Self {
        Self {
            published: Mutex::new(Vec::new()),
        }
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

fn free_loopback_port() -> TestResult<u16> {
    Ok(StdTcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

fn write_hosted_website_company(
    home: &Home,
    slug: &str,
    origin: &str,
    listen_port: u16,
    smtp_port: u16,
) -> TestResult<ProjectSlug> {
    let company = ProjectSlug::parse(slug)?;
    let company_dir = home.company_dir(&company);
    fsx::create_dir_all(company_dir.join("docs/project/concept"))?;
    fsx::write(
        company_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-{slug}\ncompany_repository: true\nmodules:\n  todos: false\n"
        ),
    )?;
    let company_yaml = format!(
        r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: {slug}
connectors:
  website:
    kind: website
    handle: "@support"
    admit: public_visitors
    allowed_origins:
      - {origin}
    listen_port: {listen_port}
email:
  host: localhost
  port: {smtp_port}
  tls: implicit
  username: mailer@{slug}.test
  password: ${{SMTP_PASS}}
  from: support@{slug}.test
jailed_runtime:
  providers:
    - provider: openai
      model: gpt-5-mini
      api_key: ${{JAIL_KEY_1}}
helpdesk:
  assistant_name: "{slug} Support"
  owner_name: "Support Team"
  daily_message_cap: 20
"#
    );
    fsx::write(company_dir.join(COMPANY_DOCUMENT), company_yaml)?;
    git_init_commit(&company_dir)?;
    let secret_src = SecretSource::Company(company.clone());
    set_secret_in(home, &secret_src, "SMTP_PASS", "smtp-secret-value")?;
    set_secret_in(home, &secret_src, "JAIL_KEY_1", "sk-jail-1")?;
    Ok(company)
}

async fn read_sse_until(
    resp: &mut reqwest::Response,
    buf: &mut String,
    needle: &str,
    timeout: Duration,
) -> TestResult<bool> {
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if buf.contains(needle) {
            return Ok(true);
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining.min(Duration::from_millis(250)), resp.chunk()).await {
            Ok(Ok(Some(chunk))) => {
                buf.push_str(&String::from_utf8_lossy(&chunk));
            }
            Ok(Ok(None)) => break,
            Ok(Err(err)) => return Err(err.into()),
            Err(_) => {}
        }
    }
    Ok(buf.contains(needle))
}

// Hosted website connector integration covering UC-VA2 (live SSE verification)
// and UC-VA5 (late-reply email fallback with sender and company isolation).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uc_va2_va5_hosted_website_connector_live_verification_and_late_reply_email_fallback()
-> TestResult {
    install_test_connectors();
    let smtp = LoopbackSmtp::start().await?;
    let nkey = nkeys::KeyPair::new_user();
    let nats = start_local_nats(&nkey.public_key())?;

    let tmp = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(tmp.path().to_path_buf());
    fsx::create_dir_all(home.root())?;

    let global_yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nticks: off\ningress:\n  url: https://in-acme.example.test\nnats:\n  local:\n    url: {}\n  seed: ${{NATS_SEED}}\n",
        nats.url
    );
    fsx::write(home.global_config(), global_yaml)?;
    set_secret_in(&home, &SecretSource::Machine, "NATS_SEED", &nkey.seed()?)?;

    // Publish the shipped public help-desk procedure so both companies are valid.
    let proc_src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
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
    let idx_yaml = serde_yaml_ng::to_string(&idx)?;
    write_file_mkdir(&home.index_file(), idx_yaml.as_bytes())?;

    let acme_port = free_loopback_port()?;
    let other_port = free_loopback_port()?;
    let acme = write_hosted_website_company(
        &home,
        "acme",
        "https://acme.example.test",
        acme_port,
        smtp.port,
    )?;
    let other = write_hosted_website_company(
        &home,
        "other-co",
        "https://other.example.test",
        other_port,
        smtp.port,
    )?;

    let now = Timestamp::from_second(1_770_500_000)?;
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);
    let loaded = Admitted::load(&home)?;
    assert!(
        loaded.generation.company(&acme).is_some(),
        "acme not admitted; findings={:?}",
        loaded.findings
    );
    assert!(
        loaded.generation.company(&other).is_some(),
        "other-co not admitted; findings={:?}",
        loaded.findings
    );
    let current = Current::new(loaded.generation);
    let env = Env::default();
    let builders = vec![RegisteredKind {
        declaration: &WEBSITE_DECLARATION,
        build: WebsiteKind::build,
    }];
    let ports = Ports::new(builders.clone(), CallMeter::new())
        .with_extra_smtp_root_ca_der(smtp.ca_der.clone());
    let (sup_tx, _sup_rx) = tokio::sync::mpsc::channel(4);
    let mut supervision = ports.start(CompanyStart {
        home: &home,
        current: &current,
        env: &env,
        clock: Arc::clone(&clock),
        publisher: Arc::new(RecordingPublisher::new()),
        supervise: sup_tx,
    })?;
    supervision.check();

    // Wait for both real hosted website HTTP listeners to bind.
    let client = reqwest::Client::new();
    let acme_base = format!("http://127.0.0.1:{acme_port}/chat/website");
    let other_base = format!("http://127.0.0.1:{other_port}/chat/website");
    let wait_ready = async |url: &str| -> TestResult {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(resp) = client.get(format!("{url}/widget.js")).send().await
                && resp.status() == reqwest::StatusCode::OK
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(format!("hosted website listener at {url} did not start").into())
    };
    wait_ready(&acme_base).await?;
    wait_ready(&other_base).await?;

    // Give the activity bridge a moment to finish subscribing to INSTRUKT_JAILED_ACTIVITY.
    tokio::time::sleep(Duration::from_millis(250)).await;

    // 1. Visitor opens a real website chat session on `acme` and connects to SSE.
    let create_resp: Value = client
        .post(format!("{acme_base}/messages"))
        .header("Origin", "https://acme.example.test")
        .json(&json!({ "client_id": "c-1", "text": "Hi, can you help me?" }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let conv_id = create_resp["conversation_id"]
        .as_str()
        .ok_or("missing conversation_id")?
        .to_owned();
    let bearer = create_resp["bearer_token"]
        .as_str()
        .ok_or("missing bearer_token")?
        .to_owned();
    let expected_sender = format!("visitor:{conv_id}");

    let mut sse = client
        .get(format!("{acme_base}/stream"))
        .header("Origin", "https://acme.example.test")
        .header("Authorization", format!("Bearer {bearer}"))
        .header("Last-Event-ID", "1")
        .send()
        .await?
        .error_for_status()?;
    let mut sse_buf = String::new();
    assert!(
        read_sse_until(
            &mut sse,
            &mut sse_buf,
            "retry: 3000",
            Duration::from_secs(3)
        )
        .await?,
        "SSE stream did not emit initial retry directive"
    );

    // 2. Mint real verification tokens for `acme` and `other-co` in `state/helpdesk.db`.
    let helpdesk = HelpdeskStore::new(&home);
    let acme_challenge = match mint_verification_token(
        &helpdesk,
        &VisitorChannelInput {
            company: &acme,
            connector: "website",
            conversation: &conv_id,
            sender_id: &expected_sender,
            sender_display: None,
            reply_context_json: None,
        },
        "verified.web@example.test",
        SignedDuration::from_hours(1),
        now,
    )? {
        MintVerificationOutcome::Issued(c) => c,
        MintVerificationOutcome::Throttled => return Err("unexpected throttle for acme".into()),
    };

    // Create a session on `other-co` and mint its own token to test company isolation.
    let other_create: Value = client
        .post(format!("{other_base}/messages"))
        .header("Origin", "https://other.example.test")
        .json(&json!({ "client_id": "o-1", "text": "Hello other company" }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let other_conv_id = other_create["conversation_id"]
        .as_str()
        .ok_or("missing other conversation_id")?
        .to_owned();
    let other_sender = format!("visitor:{other_conv_id}");
    let other_challenge = match mint_verification_token(
        &helpdesk,
        &VisitorChannelInput {
            company: &other,
            connector: "website",
            conversation: &other_conv_id,
            sender_id: &other_sender,
            sender_display: None,
            reply_context_json: None,
        },
        "other.person@example.test",
        SignedDuration::from_hours(1),
        now,
    )? {
        MintVerificationOutcome::Issued(c) => c,
        MintVerificationOutcome::Throttled => return Err("unexpected throttle for other-co".into()),
    };

    // 3. Company & sender isolation probes BEFORE real verification:
    // (a) Submitting `other-co`'s token on `acme`'s connector verify route MUST fail
    //     with 400 and leave `other-co`'s token unconsumed.
    let cross_co_resp = client
        .post(format!("{acme_base}/verify/{}", other_challenge.raw_token))
        .send()
        .await?;
    assert_eq!(cross_co_resp.status(), reqwest::StatusCode::BAD_REQUEST);
    // (b) Forged activity event with wrong company or wrong sender targeting `conv_id`
    //     MUST NOT reach `acme`'s live SSE stream.
    let forged_company_ref = channel_ref_for(&other, "website", &conv_id, &expected_sender);
    emit_verification_completed(
        &home,
        other.as_str(),
        "website",
        &conv_id,
        &forged_company_ref,
        now,
    );
    let forged_sender_ref = channel_ref_for(&acme, "website", &conv_id, "visitor:someone-else");
    emit_verification_completed(
        &home,
        acme.as_str(),
        "website",
        &conv_id,
        &forged_sender_ref,
        now,
    );
    assert!(
        !read_sse_until(
            &mut sse,
            &mut sse_buf,
            "event: verified",
            Duration::from_millis(400),
        )
        .await?,
        "forged cross-company or cross-sender verification must never notify acme's open stream"
    );

    // 4. Real verification via `/hooks/inbound/helpdesk/verify/<token>` MUST notify
    //    `acme`'s open website SSE stream live (`SC-2` / `UC-VA2`).
    let verify_url = format!("{HELPDESK_VERIFY_PREFIX}{}", acme_challenge.raw_token);
    let (status, _, _) = handle_helpdesk_verify_http(
        &home,
        "POST",
        &verify_url,
        Some("https://in-acme.example.test"),
        Some("same-origin"),
        now,
    );
    assert_eq!(status, 200);
    assert!(
        read_sse_until(
            &mut sse,
            &mut sse_buf,
            "event: verified",
            Duration::from_secs(5),
        )
        .await?,
        "open website SSE stream did not receive `event: verified`; buffer={sse_buf:?}"
    );
    assert!(
        read_sse_until(
            &mut sse,
            &mut sse_buf,
            "\"kind\":\"working\"",
            Duration::from_secs(5),
        )
        .await?,
        "open website SSE stream did not receive working activity after verification; buffer={sse_buf:?}"
    );

    // Confirm `other-co`'s token was NOT consumed by the earlier cross-company refusal.
    let other_valid = client
        .post(format!("{other_base}/verify/{}", other_challenge.raw_token))
        .send()
        .await?;
    assert_eq!(other_valid.status(), reqwest::StatusCode::OK);

    // Helper to fetch the newest website_chat_messages.seq for a conversation.
    let latest_seq = |cid: &str| -> TestResult<i64> {
        let store = HelpdeskStore::new(&home);
        let seq = store.read(|conn, _| {
            let s: i64 = conn
                .query_row(
                    "SELECT max(seq) FROM website_chat_messages WHERE conversation = ?1",
                    [cid],
                    |r| r.get(0),
                )
                .map_err(|e| instrukt_runner::state::StateError::InvalidFile {
                    path: home.helpdesk_db_file(),
                    message: e.to_string(),
                })?;
            Ok(s)
        })?;
        seq.ok_or_else(|| "helpdesk.db missing".into())
    };

    let acme_channel_ref = channel_ref_for(&acme, "website", &conv_id, &expected_sender);
    let no_env = |_: &str| None;

    // 5. While visitor SSE stream is CONNECTED: posting a reply pushes live over SSE
    //    and sends ZERO emails (`SC-6` / `UC-VA5`).
    let connected_receipt = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &home,
        company: &acme,
        channel_ref: &acme_channel_ref,
        text: "Reply while your browser tab is open.",
        builders: &builders,
        env_lookup: &no_env,
        meter: &CallMeter::new(),
        now,
        extra_smtp_root_ca_der: Some(&smtp.ca_der),
    })?;
    assert_eq!(connected_receipt.transport, HelpdeskReplyTransport::Channel);
    let seq_connected = latest_seq(&conv_id)?;
    ports.deliver_website_chat_reply(&home, &acme, "website", &conv_id, seq_connected, now)?;
    assert!(
        read_sse_until(
            &mut sse,
            &mut sse_buf,
            "Reply while your browser tab is open.",
            Duration::from_secs(3),
        )
        .await?,
        "open SSE stream did not receive live reply; buffer={sse_buf:?}"
    );
    assert_eq!(
        smtp.messages().len(),
        0,
        "connected verified visitor must receive ZERO late-reply emails"
    );

    // 6. Close the browser SSE stream (visitor closed the tab) -> posting a reply
    //    delivers EXACTLY ONE late-reply email to the verified email (`SC-6` / `UC-VA5`).
    drop(sse);
    tokio::time::sleep(Duration::from_millis(200)).await;

    let disconnected_receipt = send_helpdesk_reply(HelpdeskReplyRequest {
        home: &home,
        company: &acme,
        channel_ref: &acme_channel_ref,
        text: "Follow-up after you closed the tab.",
        builders: &builders,
        env_lookup: &no_env,
        meter: &CallMeter::new(),
        now,
        extra_smtp_root_ca_der: Some(&smtp.ca_der),
    })?;
    assert_eq!(
        disconnected_receipt.transport,
        HelpdeskReplyTransport::Channel
    );
    let seq_disconnected = latest_seq(&conv_id)?;
    ports.deliver_website_chat_reply(&home, &acme, "website", &conv_id, seq_disconnected, now)?;

    let emails_after_disconnected = smtp.messages();
    assert_eq!(
        emails_after_disconnected.len(),
        1,
        "disconnected verified visitor must receive exactly one late-reply email"
    );
    assert!(
        emails_after_disconnected[0]
            .0
            .contains("verified.web@example.test"),
        "expected email to verified.web@example.test, got {:?}",
        emails_after_disconnected[0].0
    );
    assert!(
        emails_after_disconnected[0]
            .1
            .contains("Follow-up after you closed the tab."),
        "email body must carry the persisted reply"
    );

    // 7. Disconnected UNVERIFIED visitor (plus wrong-sender & wrong-company links for
    //    the same conversation id) MUST receive ZERO emails.
    let unverified_create: Value = client
        .post(format!("{acme_base}/messages"))
        .header("Origin", "https://acme.example.test")
        .json(&json!({ "client_id": "u-1", "text": "Unverified question" }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let unverified_conv = unverified_create["conversation_id"]
        .as_str()
        .ok_or("missing unverified conversation_id")?
        .to_owned();

    // Plant verified links under (a) wrong sender in `acme` and (b) `other-co` with
    // the same conversation ID — neither may leak to `acme`'s unverified visitor.
    let wrong_sender_ch = match mint_verification_token(
        &helpdesk,
        &VisitorChannelInput {
            company: &acme,
            connector: "website",
            conversation: &unverified_conv,
            sender_id: "other-sender-not-visitor",
            sender_display: None,
            reply_context_json: None,
        },
        "wrong.sender@example.test",
        SignedDuration::from_hours(1),
        now,
    )? {
        MintVerificationOutcome::Issued(c) => c,
        MintVerificationOutcome::Throttled => return Err("unexpected throttle".into()),
    };
    let (ws_status, _, _) = handle_helpdesk_verify_http(
        &home,
        "POST",
        &format!("{HELPDESK_VERIFY_PREFIX}{}", wrong_sender_ch.raw_token),
        Some("https://in-acme.example.test"),
        Some("same-origin"),
        now,
    );
    assert_eq!(ws_status, 200);

    let wrong_co_ch = match mint_verification_token(
        &helpdesk,
        &VisitorChannelInput {
            company: &other,
            connector: "website",
            conversation: &unverified_conv,
            sender_id: &format!("visitor:{unverified_conv}"),
            sender_display: None,
            reply_context_json: None,
        },
        "wrong.company@example.test",
        SignedDuration::from_hours(1),
        now,
    )? {
        MintVerificationOutcome::Issued(c) => c,
        MintVerificationOutcome::Throttled => return Err("unexpected throttle".into()),
    };
    let (wc_status, _, _) = handle_helpdesk_verify_http(
        &home,
        "POST",
        &format!("{HELPDESK_VERIFY_PREFIX}{}", wrong_co_ch.raw_token),
        Some("https://in-acme.example.test"),
        Some("same-origin"),
        now,
    );
    assert_eq!(wc_status, 200);

    // Persist an agent reply directly to `acme`'s unverified website conversation and
    // run `deliver_website_chat_reply` with zero open streams.
    let unverified_msg = instrukt_company::website_chat::_store::append_reply_and_event(
        &home,
        &acme,
        "website",
        &unverified_conv,
        instrukt_company::website_chat::ChatAuthor::Agent,
        "Reply to unverified visitor.",
        now,
    )?;
    ports.deliver_website_chat_reply(
        &home,
        &acme,
        "website",
        &unverified_conv,
        unverified_msg.seq,
        now,
    )?;

    assert_eq!(
        smtp.messages().len(),
        1,
        "unverified visitor (and wrong-sender / wrong-company verified rows) must receive ZERO emails"
    );

    Ok(())
}
