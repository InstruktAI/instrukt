//! Integration tests exercising `instrukt-company`'s existing public surfaces
//! (`Ports`, `CompanyPorts`, `send_explicit_reply`, `prune_settled_turns`) for
//! push-connector registration partitioning, route withholding, persisted reply
//! destination resolution, private sign-in DM targeting, and per-piece
//! registration re-verification.

use std::collections::BTreeMap;
use std::error::Error;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use instrukt_company::RegisteredKind;
use instrukt_company::conversations::{
    ConversationError, ExplicitReply, InboundConversationMessage, Ports, prune_settled_turns,
    send_explicit_reply,
};
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CapturedSource, Connector, ConnectorError,
    ContextSelector, Declaration, Declared, DirectMessageError, DirectMessageReceipt, Field,
    IdentifierFormat, Inbox, Incoming, Kind, Limits, PermissionCheck, Place, PostOrigin,
    ReplyReferenceEnvelope, RequestContext, Rule, SecretResolver, Sender, Transport,
    canonical_registration,
};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Configuration, Current, Env, FindingKind,
    GLOBAL_SCHEMA_VERSION, NativeCapabilities, RuntimeDeclaration, install_connector_declarations,
    install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_outside::CallMeter;
use instrukt_runner::consumers::{KeyedDelivery, KeyedOutcome};
use instrukt_runner::interfaces::{CompanyPorts, CompanyStart, ConversationConsumerContext};
use instrukt_runner::runtime::{RuntimeAdapter, RuntimeRegistry};
use instrukt_test_support::repo;
use jiff::{SignedDuration, Timestamp};
use tokio::sync::{mpsc, watch};

type TestResult = Result<(), Box<dyn Error>>;

const INGRESS_ID: &str = "0123456789abcdef0123456789abcdef";
const TENANT_A: &str = "11111111-1111-4111-8111-111111111111";
const APP_A: &str = "22222222-2222-4222-8222-222222222222";
const APP_B: &str = "33333333-3333-4333-8333-333333333333";

static TEST_RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
    name: "t3",
    purges_threads: true,
    worktree_create: true,
    worktree_attach: true,
    cold_text_source: true,
    link: false,
    notify: false,
    unattended_agent_selection: true,
    native_capabilities: NativeCapabilities {
        shared_delegation: true,
        worktree_attach: true,
        agent_selection: true,
    },
    turn_files: None,
    shipped_yaml: "",
    legacy_history_normalizer: None,
};
static TEST_RUNTIMES: [&RuntimeDeclaration; 1] = [&TEST_RUNTIME];

static TEAMS_FIELDS: &[Field] = &[
    Field {
        name: "tenant_id",
        rule: Rule::Identifier {
            required: true,
            default: None,
            format: IdentifierFormat::Guid,
            meaning: "tenant id",
        },
    },
    Field {
        name: "app_id",
        rule: Rule::Identifier {
            required: true,
            default: None,
            format: IdentifierFormat::Guid,
            meaning: "app id",
        },
    },
];
static TEAMS_REG_FIELDS: &[&str] = &["tenant_id", "app_id"];
static TEAMS_DECL: Declaration = Declaration {
    key: "teams",
    transport: Transport::Push {
        registration_fields: TEAMS_REG_FIELDS,
        supports_handshake: false,
        verification_secrets: &[],
    },
    message_chars: 12,
    fields: TEAMS_FIELDS,
    setup: "",
    manifest: None,
};
static TEST_CONNECTORS: [&Declaration; 1] = [&TEAMS_DECL];

fn install_declarations() {
    install_runtime_declarations(&TEST_RUNTIMES);
    install_connector_declarations(&TEST_CONNECTORS);
}

fn reg_for(tenant_id: &str, app_id: &str) -> String {
    let mut map = BTreeMap::new();
    map.insert("tenant_id".to_owned(), tenant_id.to_owned());
    map.insert("app_id".to_owned(), app_id.to_owned());
    canonical_registration("teams", &map)
}

fn make_envelope(
    registration: &str,
    conversation: &str,
    activity_at: Timestamp,
    destination: &str,
) -> Result<String, Box<dyn Error>> {
    Ok(serde_json::to_string(&ReplyReferenceEnvelope {
        version: 1,
        registration: registration.to_owned(),
        conversation: conversation.to_owned(),
        activity_at,
        destination: destination.to_owned(),
    })?)
}

struct TeamsHomeSpec<'a> {
    ingress_url: &'a str,
    tenant_id: &'a str,
    app_id: &'a str,
    session_scope: Option<&'a str>,
}

fn write_teams_home(home: &Home, company: &ProjectSlug, spec: TeamsHomeSpec<'_>) -> TestResult {
    let TeamsHomeSpec {
        ingress_url,
        tenant_id: route_tenant,
        app_id: route_app,
        session_scope,
    } = spec;
    let company_tenant = route_tenant;
    let company_app = route_app;
    fsx::create_dir_all(home.state_dir())?;
    let company_dir = home.company_dir(company);
    fsx::create_dir_all(&company_dir)?;
    fsx::write(home.machine_id_file(), format!("{INGRESS_ID}\n"))?;
    let global_yaml = format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "nats:\n",
            "  local:\n",
            "    url: nats://127.0.0.1:4222\n",
            "ingress:\n",
            "  computer: '{ingress}'\n",
            "  port: 8787\n",
            "  url: '{ingress_url}'\n",
            "  conversations:\n",
            "    route_acme_teams:\n",
            "      kind: teams\n",
            "      computer: '{ingress}'\n",
            "      company: {company}\n",
            "      connector: teams\n",
            "      registration:\n",
            "        tenant_id: '{route_tenant}'\n",
            "        app_id: '{route_app}'\n",
        ),
        v = GLOBAL_SCHEMA_VERSION,
        ingress = INGRESS_ID,
        ingress_url = ingress_url,
        company = company.as_str(),
        route_tenant = route_tenant,
        route_app = route_app,
    );
    fsx::write(home.global_config(), global_yaml)?;
    let scope_line = session_scope
        .map(|s| format!("    session_scope: {s}\n"))
        .unwrap_or_default();
    let company_yaml = format!(
        concat!(
            "schema_version: {v}\n",
            "company: {company}\n",
            "connectors:\n",
            "  teams:\n",
            "    kind: teams\n",
            "    handle: '@office'\n",
            "{scope_line}",
            "    tenant_id: '{company_tenant}'\n",
            "    app_id: '{company_app}'\n",
        ),
        v = COMPANY_SCHEMA_VERSION,
        company = company.as_str(),
        scope_line = scope_line,
        company_tenant = company_tenant,
        company_app = company_app,
    );
    fsx::write(company_dir.join(COMPANY_DOCUMENT), company_yaml)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fsx::atomic_write_with_permissions(
            &company_dir.join("secrets.env"),
            b"",
            std::fs::Permissions::from_mode(0o600),
        )?;
    }
    if !company_dir.join(".git").exists() {
        repo::git(&company_dir, ["init", "--quiet", "--initial-branch=main"])?;
    }
    repo::git(&company_dir, ["add", COMPANY_DOCUMENT])?;
    let staged = repo::git(&company_dir, ["diff", "--cached", "--name-only"])?;
    if !staged.trim().is_empty() {
        repo::git(&company_dir, ["commit", "--quiet", "-m", "update company"])?;
    }
    index::write_assistance_index(home)?;
    Ok(())
}

fn init_home(
    tenant_id: &str,
    app_id: &str,
    session_scope: Option<&str>,
) -> Result<(tempfile::TempDir, Home, ProjectSlug), Box<dyn Error>> {
    install_declarations();
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    let acme = ProjectSlug::parse("acme")?;
    write_teams_home(
        &home,
        &acme,
        TeamsHomeSpec {
            ingress_url: "https://ingress.example.test",
            tenant_id,
            app_id,
            session_scope,
        },
    )?;
    Ok((root, home, acme))
}

#[derive(Default)]
struct StubConnectorRecorder {
    answers: Mutex<Vec<(String, String, Option<String>)>>,
    dms: Mutex<Vec<(String, Option<String>)>>,
    /// Whether the directory reports every sender as an administrator.
    administrator: std::sync::atomic::AtomicBool,
    /// Refuse a private message that names no held conversation.
    no_personal_chat: std::sync::atomic::AtomicBool,
}

static RECORDERS: std::sync::OnceLock<
    Mutex<std::collections::HashMap<String, Arc<StubConnectorRecorder>>>,
> = std::sync::OnceLock::new();
static NEXT_RECORDER_ID: AtomicUsize = AtomicUsize::new(1);

fn register_recorder() -> (String, Arc<StubConnectorRecorder>) {
    let id = format!("rec-{}", NEXT_RECORDER_ID.fetch_add(1, Ordering::SeqCst));
    let rec = Arc::new(StubConnectorRecorder::default());
    let map = RECORDERS.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        guard.insert(id.clone(), Arc::clone(&rec));
    }
    (id, rec)
}

fn lookup_recorder(id: Option<String>) -> Arc<StubConnectorRecorder> {
    id.and_then(|key| {
        RECORDERS
            .get()
            .and_then(|m| m.lock().ok())
            .and_then(|g| g.get(&key).cloned())
    })
    .unwrap_or_else(|| Arc::new(StubConnectorRecorder::default()))
}

struct RecordingTeamsConnector {
    recorder: Arc<StubConnectorRecorder>,
}

#[async_trait]
impl Connector for RecordingTeamsConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: 120,
            working_refresh: None,
        }
    }
    async fn check_permissions(&self) -> Result<PermissionCheck, ConnectorError> {
        Ok(PermissionCheck::Ready)
    }
    async fn listen(
        &self,
        inbox: Arc<dyn Inbox>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        inbox.connected();
        let _ = shutdown.wait_for(|v| *v).await;
        Ok(())
    }
    async fn admit(&self, _sender: &str) -> Admission {
        Admission::Admitted(Sender {
            name: "Ada".to_owned(),
            email: Some("ada@acme.example".to_owned()),
            is_admin: self.recorder.administrator.load(Ordering::SeqCst),
        })
    }
    async fn capture(
        &self,
        _: &str,
        _: &str,
        text: &str,
        _: RequestContext<'_>,
        _: &mut dyn ContextSelector,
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
        _: Option<&PostOrigin>,
        ctx: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        if let Ok(mut list) = self.recorder.answers.lock() {
            list.push((
                conversation.to_owned(),
                part.to_owned(),
                ctx.reply_reference.map(str::to_owned),
            ));
        }
        Ok(AnswerReceipt {
            message_id: Some("ans-1".to_owned()),
            posted_at: None,
        })
    }
    async fn direct_message(
        &self,
        recipient: &str,
        _: &str,
        ctx: RequestContext<'_>,
    ) -> Result<DirectMessageReceipt, DirectMessageError> {
        if self.recorder.no_personal_chat.load(Ordering::SeqCst) && ctx.reply_reference.is_none() {
            return Err(DirectMessageError::Final(
                "the app is not installed for them".to_owned(),
            ));
        }
        if let Ok(mut list) = self.recorder.dms.lock() {
            list.push((recipient.to_owned(), ctx.reply_reference.map(str::to_owned)));
        }
        Ok(DirectMessageReceipt {
            channel: Some("a:1personal".to_owned()),
            message_id: Some("dm-1".to_owned()),
        })
    }
    async fn turn_away(
        &self,
        _: &str,
        _: &str,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    async fn unavailable_notice(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    fn place(&self, c: &str, m: &str) -> Place {
        Place(c.to_owned(), m.to_owned())
    }
    async fn status(
        &self,
        _: &Place,
        _: Option<&str>,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
}

struct RecordingTeamsKind {
    recorder: Arc<StubConnectorRecorder>,
}

impl Kind for RecordingTeamsKind {
    fn declaration(&self) -> &'static Declaration {
        &TEAMS_DECL
    }
    fn open(
        &self,
        _: &str,
        _: &str,
        _: &Declared,
        _: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        Ok(Box::new(RecordingTeamsConnector {
            recorder: Arc::clone(&self.recorder),
        }))
    }
}

fn build_recording_kind(
    ctx: instrukt_company::KindBuildContext<'_>,
) -> Result<Box<dyn Kind>, ConnectorError> {
    Ok(Box::new(RecordingTeamsKind {
        recorder: lookup_recorder((ctx.env)("TEST_RECORDER_ID")),
    }))
}

#[path = "support/index.rs"]
mod index;
#[path = "support/publisher.rs"]
mod publisher;
#[path = "support/runtime.rs"]
mod runtime;

use publisher::NoopPublisher;
use runtime::{FakeRuntimeAdapter, FakeRuntimeConfig, StubRuntimeFactory};

fn new_adapter() -> Arc<FakeRuntimeAdapter> {
    Arc::new(FakeRuntimeAdapter::new(FakeRuntimeConfig::default()))
}

fn created_sessions(adapter: &FakeRuntimeAdapter) -> Vec<SessionRef> {
    adapter
        .created
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

fn deliver_incoming(
    home: &Home,
    rec_id: &str,
    adapter: Arc<FakeRuntimeAdapter>,
    incoming: Incoming,
    now: Timestamp,
) -> Result<KeyedOutcome, Box<dyn Error>> {
    let candidate = Admitted::load(home)?;
    assert!(
        candidate.complete,
        "admitted generation must be complete: {:?}",
        candidate.findings
    );
    let current = Current::new(candidate.generation);
    let (tx, rx) = watch::channel(false);
    if let Ok(mut guard) = adapter.on_dispatched.lock() {
        *guard = Some(tx);
    }
    let runtimes = RuntimeRegistry::new().with(Arc::new(StubRuntimeFactory {
        adapter: adapter as Arc<dyn RuntimeAdapter>,
    }));
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);
    let env = Env::from_pairs([("TEST_RECORDER_ID", rec_id)]);
    let ports = Ports::new(
        vec![RegisteredKind {
            declaration: &TEAMS_DECL,
            build: build_recording_kind,
        }],
        CallMeter::new(),
    );
    let (supervise_tx, _supervise_rx) = mpsc::channel(4);
    let mut supervision = ports.start(CompanyStart {
        home,
        current: &current,
        env: &env,
        clock: Arc::clone(&clock),
        publisher: Arc::new(NoopPublisher),
        supervise: supervise_tx,
    })?;
    supervision.check();
    let handler = ports.conversation_handler(ConversationConsumerContext {
        home: home.clone(),
        current,
        env,
        runtimes,
        clock,
        session_attribution: None,
    })?;
    let wire = InboundConversationMessage {
        company: "acme".to_owned(),
        incoming,
        visitor_trigger: None,
    };
    let delivery = KeyedDelivery {
        payload: serde_json::to_vec(&wire)?,
        sequence: 1,
        delivered: 1,
        published: now,
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let outcome = rt.block_on(handler.handle(delivery, rx));
    drop(handler);
    drop(supervision);
    assert!(
        matches!(outcome, KeyedOutcome::Ack | KeyedOutcome::Interrupted),
        "unexpected handler outcome: {outcome:?}"
    );
    Ok(KeyedOutcome::Ack)
}

fn make_incoming(
    conv: &str,
    msg: &str,
    sender: &str,
    is_direct: bool,
    reg: &str,
    reply_ref: &str,
    now: Timestamp,
) -> Incoming {
    Incoming {
        connector: "teams".to_owned(),
        conversation: conv.to_owned(),
        message: msg.to_owned(),
        sender: sender.to_owned(),
        sender_display: None,
        written_at: now,
        text: "Hello".to_owned(),
        is_direct,
        thread: None,
        attachments: Vec::new(),
        registration: Some(reg.to_owned()),
        reply_reference: Some(reply_ref.to_owned()),
        edit: None,
        channel: None,
    }
}

fn reply_builders() -> Vec<RegisteredKind> {
    vec![RegisteredKind {
        declaration: &TEAMS_DECL,
        build: build_recording_kind,
    }]
}

fn send_reply(
    home: &Home,
    rec_id: &str,
    caller: &SessionRef,
    adapter: &dyn RuntimeAdapter,
    requested_conversation: Option<&str>,
    text: &str,
    now: Timestamp,
) -> Result<instrukt_company::conversations::PostedReply, ConversationError> {
    let builders = reply_builders();
    let env_lookup = |k: &str| (k == "TEST_RECORDER_ID").then(|| rec_id.to_owned());
    send_explicit_reply(ExplicitReply {
        home,
        caller,
        adapter,
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &CallMeter::new(),
        requested_conversation,
        text,
        thread_link: false,
        now,
    })
}

fn send_sign_in_dm(
    home: &Home,
    rec_id: &str,
    recipient: &str,
    now: Timestamp,
) -> Result<(), String> {
    let builders = reply_builders();
    let env_lookup = |key: &str| (key == "TEST_RECORDER_ID").then(|| rec_id.to_owned());
    let company = ProjectSlug::parse("acme").map_err(|e| e.to_string())?;
    instrukt_company::conversations::send_sign_in_direct_message(
        instrukt_company::conversations::SignInDirectMessageRequest {
            home,
            company: &company,
            connector: "teams",
            conversation: "a:1personal",
            recipient,
            text: "To let the agent use calendar as you, sign in here: https://auth.example/go",
            builders: &builders,
            env_lookup: &env_lookup,
            meter: &CallMeter::new(),
            gate: None,
            now,
        },
    )
}

#[test]
fn explicit_reply_honors_configuration_route_withholding_for_missing_destination_key() -> TestResult
{
    const REMOTE_INGRESS_ID: &str = "fedcba9876543210fedcba9876543210";
    const XKEY_PUB_A: &str = "XAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const XKEY_PUB_B: &str = "XBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

    let (_root, home, acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, rec) = register_recorder();
    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let reg_a = reg_for(TENANT_A, APP_A);
    let env_a = make_envelope(
        &reg_a,
        "19:chat@thread.v2",
        now,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    let adapter = new_adapter();
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-1",
                "oid-ada",
                false,
                &reg_a,
                &env_a,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );
    let session = created_sessions(&adapter)[0].clone();

    // Switch to a structurally valid remote route targeting this computer with
    // identical tenant_id/app_id, but leave destination_private_key (${DST_KEY})
    // unset in company secrets.env. Raw `Configuration::load_global` parses and
    // accepts this route, whereas `Admitted::load` withholds it.
    let remote_global_yaml = format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "nats:\n",
            "  local:\n",
            "    url: nats://127.0.0.1:4222\n",
            "  cluster:\n",
            "    url: tls://cluster.example.test:4222\n",
            "ingress:\n",
            "  computer: '{remote_ingress}'\n",
            "  port: 8787\n",
            "  url: 'https://ingress.example.test'\n",
            "  conversations:\n",
            "    route_acme_teams:\n",
            "      kind: teams\n",
            "      computer: '{dest}'\n",
            "      company: {company}\n",
            "      connector: teams\n",
            "      registration:\n",
            "        tenant_id: '{tenant}'\n",
            "        app_id: '{app}'\n",
            "      ingress_public_key: '{pub_a}'\n",
            "      destination_public_key: '{pub_b}'\n",
            "      ingress_private_key: '${{ING_KEY}}'\n",
            "      destination_private_key: '${{DST_KEY}}'\n",
        ),
        v = GLOBAL_SCHEMA_VERSION,
        remote_ingress = REMOTE_INGRESS_ID,
        dest = INGRESS_ID,
        company = acme.as_str(),
        tenant = TENANT_A,
        app = APP_A,
        pub_a = XKEY_PUB_A,
        pub_b = XKEY_PUB_B,
    );
    fsx::write(home.global_config(), remote_global_yaml)?;

    assert!(
        Configuration::load_global(&home)?
            .conversation_routes()?
            .contains_key("route_acme_teams")
    );
    let admitted = Admitted::load(&home)?;
    assert!(admitted.generation.conversation_routes().is_empty());
    assert!(
        admitted
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::ConversationRouteWithheld)
    );

    let res = send_reply(
        &home,
        &rec_id,
        &session,
        adapter.as_ref(),
        None,
        "blocked",
        now,
    );
    assert!(matches!(res, Err(ConversationError::Refused(_))));
    assert!(
        rec.answers
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .is_empty()
    );
    Ok(())
}

#[test]
fn same_name_connector_replacement_isolates_conversation_scope_and_blocks_former_binding()
-> TestResult {
    let (_root, home, acme) = init_home(TENANT_A, APP_A, Some("conversation"))?;
    let (rec_id, _rec) = register_recorder();
    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let reg_a = reg_for(TENANT_A, APP_A);
    let env_a = make_envelope(
        &reg_a,
        "19:chat@thread.v2",
        now,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    let adapter = new_adapter();
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-a1",
                "oid-ada",
                false,
                &reg_a,
                &env_a,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );
    let session_a = created_sessions(&adapter)[0].clone();

    // Replace same-named `teams` connector with new app_id registration B.
    write_teams_home(
        &home,
        &acme,
        TeamsHomeSpec {
            ingress_url: "https://ingress.example.test",
            tenant_id: TENANT_A,
            app_id: APP_B,
            session_scope: Some("conversation"),
        },
    )?;
    let reg_b = reg_for(TENANT_A, APP_B);
    let env_b = make_envelope(
        &reg_b,
        "19:chat@thread.v2",
        now + SignedDuration::from_mins(1),
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-b1",
                "oid-ada",
                false,
                &reg_b,
                &env_b,
                now + SignedDuration::from_mins(1),
            ),
            now + SignedDuration::from_mins(1),
        )?,
        KeyedOutcome::Ack
    );
    let sessions = created_sessions(&adapter);
    assert_eq!(sessions.len(), 2);
    assert_ne!(sessions[0], sessions[1]);

    // Former registration's session is refused when attempting to reply.
    assert!(matches!(
        send_reply(
            &home,
            &rec_id,
            &session_a,
            adapter.as_ref(),
            None,
            "stale",
            now
        ),
        Err(ConversationError::Refused(_))
    ));
    Ok(())
}

#[test]
fn same_name_connector_replacement_isolates_company_scope_and_blocks_former_binding() -> TestResult
{
    let (_root, home, acme) = init_home(TENANT_A, APP_A, Some("company"))?;
    let (rec_id, _rec) = register_recorder();
    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let reg_a = reg_for(TENANT_A, APP_A);
    let env_a = make_envelope(
        &reg_a,
        "19:chat@thread.v2",
        now,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    let adapter = new_adapter();
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-a1",
                "oid-ada",
                false,
                &reg_a,
                &env_a,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );
    let session_a = created_sessions(&adapter)[0].clone();

    write_teams_home(
        &home,
        &acme,
        TeamsHomeSpec {
            ingress_url: "https://ingress.example.test",
            tenant_id: TENANT_A,
            app_id: APP_B,
            session_scope: Some("company"),
        },
    )?;
    let reg_b = reg_for(TENANT_A, APP_B);
    let env_b = make_envelope(
        &reg_b,
        "19:other@thread.v2",
        now + SignedDuration::from_mins(1),
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:other@thread.v2",
                "m-b1",
                "oid-ada",
                false,
                &reg_b,
                &env_b,
                now + SignedDuration::from_mins(1),
            ),
            now + SignedDuration::from_mins(1),
        )?,
        KeyedOutcome::Ack
    );
    let sessions = created_sessions(&adapter);
    assert_eq!(sessions.len(), 2);
    let session_b = sessions[1].clone();
    assert_ne!(session_a, session_b);

    // Company-scope session B cannot target conversation seen only under registration A.
    assert!(matches!(
        send_reply(
            &home,
            &rec_id,
            &session_b,
            adapter.as_ref(),
            Some("19:chat@thread.v2"),
            "cross-reg",
            now,
        ),
        Err(ConversationError::Refused(_))
    ));
    assert!(matches!(
        send_reply(
            &home,
            &rec_id,
            &session_a,
            adapter.as_ref(),
            None,
            "stale",
            now
        ),
        Err(ConversationError::Refused(_))
    ));
    Ok(())
}

#[test]
fn region_change_preserves_session_and_selects_latest_immutable_activity() -> TestResult {
    let (_root, home, _acme) = init_home(TENANT_A, APP_A, Some("company"))?;
    let (rec_id, rec) = register_recorder();
    let reg = reg_for(TENANT_A, APP_A);
    let adapter = new_adapter();

    let t1: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let t2: Timestamp = "2026-12-01T10:05:00Z".parse()?;
    let t0: Timestamp = "2026-12-01T09:55:00Z".parse()?;
    let env_emea = make_envelope(
        &reg,
        "19:chat@thread.v2",
        t1,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    let env_amer = make_envelope(
        &reg,
        "19:chat@thread.v2",
        t2,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/amer/"}"#,
    )?;
    let env_apac = make_envelope(
        &reg,
        "19:chat@thread.v2",
        t0,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/apac/"}"#,
    )?;

    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-1",
                "oid-ada",
                false,
                &reg,
                &env_emea,
                t1
            ),
            t1,
        )?,
        KeyedOutcome::Ack
    );
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-2",
                "oid-ada",
                false,
                &reg,
                &env_amer,
                t2
            ),
            t2,
        )?,
        KeyedOutcome::Ack
    );
    // Out-of-order older activity delivered last must NOT overwrite newer t2 destination.
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-3",
                "oid-ada",
                false,
                &reg,
                &env_apac,
                t2 + SignedDuration::from_mins(1),
            ),
            t2 + SignedDuration::from_mins(1),
        )?,
        KeyedOutcome::Ack
    );
    let sessions = created_sessions(&adapter);
    assert_eq!(
        sessions.len(),
        1,
        "region change must preserve session identity"
    );

    let _ = send_reply(
        &home,
        &rec_id,
        &sessions[0],
        adapter.as_ref(),
        Some("19:chat@thread.v2"),
        "region check",
        t2 + SignedDuration::from_mins(2),
    )?;
    let answers = rec
        .answers
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?;
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].2.as_deref(), Some(env_amer.as_str()));
    Ok(())
}

#[test]
fn persisted_reply_reference_accepts_identical_timestamp_tie_with_same_destination() -> TestResult {
    let (_root, home, _acme) = init_home(TENANT_A, APP_A, Some("company"))?;
    let (rec_id, rec) = register_recorder();
    let reg = reg_for(TENANT_A, APP_A);
    let adapter = new_adapter();
    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let env_same = make_envelope(
        &reg,
        "19:tie@thread.v2",
        now,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;

    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:tie@thread.v2",
                "t-1",
                "oid-ada",
                false,
                &reg,
                &env_same,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:tie@thread.v2",
                "t-2",
                "oid-ada",
                false,
                &reg,
                &env_same,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );
    let session = created_sessions(&adapter)[0].clone();
    let _ = send_reply(
        &home,
        &rec_id,
        &session,
        adapter.as_ref(),
        Some("19:tie@thread.v2"),
        "same tie ok",
        now,
    )?;
    let answers = rec
        .answers
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?;
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].2.as_deref(), Some(env_same.as_str()));
    Ok(())
}

#[test]
fn persisted_reply_reference_refuses_identical_timestamp_tie_with_distinct_destinations()
-> TestResult {
    let (_root, home, _acme) = init_home(TENANT_A, APP_A, Some("company"))?;
    let (rec_id, _rec) = register_recorder();
    let reg = reg_for(TENANT_A, APP_A);
    let adapter = new_adapter();
    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let env_a = make_envelope(
        &reg,
        "19:tie@thread.v2",
        now,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    let env_b = make_envelope(
        &reg,
        "19:tie@thread.v2",
        now,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/amer/"}"#,
    )?;

    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:tie@thread.v2",
                "t-1",
                "oid-ada",
                false,
                &reg,
                &env_a,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:tie@thread.v2",
                "t-2",
                "oid-ada",
                false,
                &reg,
                &env_b,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );
    let session = created_sessions(&adapter)[0].clone();
    let res = send_reply(
        &home,
        &rec_id,
        &session,
        adapter.as_ref(),
        Some("19:tie@thread.v2"),
        "distinct tie refused",
        now,
    );
    assert!(matches!(res, Err(ConversationError::Refused(_))));
    Ok(())
}

#[test]
fn prune_settled_turns_partitions_by_registration_and_only_marks_matching_binding() -> TestResult {
    let (_root, home, acme) = init_home(TENANT_A, APP_A, Some("company"))?;
    let (rec_id, _rec) = register_recorder();
    let reg_a = reg_for(TENANT_A, APP_A);
    let adapter = new_adapter();
    let base: Timestamp = "2026-01-01T00:00:00Z".parse()?;
    let env_a = make_envelope(
        &reg_a,
        "19:chat@thread.v2",
        base,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-a-seed",
                "oid-ada",
                false,
                &reg_a,
                &env_a,
                base
            ),
            base,
        )?,
        KeyedOutcome::Ack
    );

    // Replace with registration B and deliver one turn under B.
    write_teams_home(
        &home,
        &acme,
        TeamsHomeSpec {
            ingress_url: "https://ingress.example.test",
            tenant_id: TENANT_A,
            app_id: APP_B,
            session_scope: Some("company"),
        },
    )?;
    let reg_b = reg_for(TENANT_A, APP_B);
    let env_b = make_envelope(
        &reg_b,
        "19:chat@thread.v2",
        base,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-b-seed",
                "oid-ada",
                false,
                &reg_b,
                &env_b,
                base
            ),
            base,
        )?,
        KeyedOutcome::Ack
    );

    // Settle registration A's turn at `base` (older than retention) and
    // registration B's turn 24h before `prune_now` (recent) through public replies.
    let sessions = created_sessions(&adapter);
    assert_eq!(sessions.len(), 2);
    let session_a = sessions[0].clone();
    let session_b = sessions[1].clone();
    let cmd_a = adapter.created_command_ids.lock().unwrap()[0].clone();
    let cmd_b = adapter.created_command_ids.lock().unwrap()[1].clone();

    let completed_thread =
        |session: SessionRef, cmd_id: &str, at: Timestamp| -> instrukt_runner::runtime::Thread {
            instrukt_runner::runtime::Thread {
                session,
                project_id: Some("proj-1".into()),
                title: Some("Acme".into()),
                lifecycle: instrukt_runner::runtime::ThreadLifecycle::from_observation(
                    instrukt_runner::runtime::SessionState::InputReady,
                    instrukt_runner::runtime::Presence::Present,
                    None,
                )
                .unwrap(),
                branch: None,
                worktree: None,
                provider: None,
                model: None,
                interrupted: false,
                settled: false,
                settled_at: None,
                native_status: instrukt_runner::runtime::SessionState::InputReady
                    .as_str()
                    .to_owned(),
                run_id: None,
                recent_turns: vec![instrukt_runner::runtime::ObservedTurn {
                    run_id: instrukt_core::ids::RunId::parse("run-1").unwrap(),
                    input_id: Some(instrukt_core::ids::InputId::parse(cmd_id).unwrap()),
                    continues: None,
                    state: instrukt_runner::runtime::TurnState::Completed {
                        started_at: at,
                        completed_at: at,
                    },
                }],
                activity: None,
            }
        };

    let prune_now: Timestamp = "2026-12-01T00:00:00Z".parse()?;
    let recent_settled = prune_now - SignedDuration::from_hours(24);
    send_reply(
        &home,
        &rec_id,
        &session_b,
        adapter.as_ref(),
        Some("19:chat@thread.v2"),
        "reply B",
        recent_settled,
    )?;
    *adapter.override_thread.lock().unwrap() =
        Some(completed_thread(session_b.clone(), &cmd_b, recent_settled));
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-b-seed",
                "oid-ada",
                false,
                &reg_b,
                &env_b,
                base
            ),
            recent_settled,
        )?,
        KeyedOutcome::Ack
    );

    // Switch config back to registration A briefly to reply and settle registration A's turn at `base`.
    write_teams_home(
        &home,
        &acme,
        TeamsHomeSpec {
            ingress_url: "https://ingress.example.test",
            tenant_id: TENANT_A,
            app_id: APP_A,
            session_scope: Some("company"),
        },
    )?;
    *adapter.override_thread.lock().unwrap() = None;
    send_reply(
        &home,
        &rec_id,
        &session_a,
        adapter.as_ref(),
        Some("19:chat@thread.v2"),
        "reply A",
        base,
    )?;
    *adapter.override_thread.lock().unwrap() =
        Some(completed_thread(session_a.clone(), &cmd_a, base));
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:chat@thread.v2",
                "m-a-seed",
                "oid-ada",
                false,
                &reg_a,
                &env_a,
                base
            ),
            base,
        )?,
        KeyedOutcome::Ack
    );
    *adapter.override_thread.lock().unwrap() = None;

    let removed = prune_settled_turns(&home, prune_now)?;
    assert_eq!(
        removed, 1,
        "only registration A's expired settled turn must be pruned"
    );

    // Evaluate cold membership under company `acme` scope on the same state DB.
    fsx::write(
        home.root()
            .parent()
            .ok_or("missing home parent")?
            .join("company.yaml"),
        format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n"),
    )?;
    let ports = Ports::new(reply_builders(), CallMeter::new());
    let mem = ports.cold_membership(&home)?;
    let unknown = instrukt_core::ids::InputId::parse("cmd-unknown")?;
    let known_b = instrukt_core::ids::InputId::parse(&cmd_b)?;
    assert_eq!(
        mem.input(&session_a, Some(&unknown), None),
        instrukt_runner::interfaces::Membership::Unavailable,
        "registration A's binding must be marked turns_pruned = 1"
    );
    assert_eq!(
        mem.input(&session_b, Some(&unknown), None),
        instrukt_runner::interfaces::Membership::NotMember,
        "registration B's binding must remain turns_pruned = 0"
    );
    assert_eq!(
        mem.input(&session_b, Some(&known_b), None),
        instrukt_runner::interfaces::Membership::Confirmed,
        "registration B's settled turn must remain unpruned"
    );
    Ok(())
}

#[test]
fn sign_in_dm_ignores_shared_conversations_and_other_registrations() -> TestResult {
    let (_root, home, acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, rec) = register_recorder();
    let reg_a = reg_for(TENANT_A, APP_A);
    let adapter = new_adapter();
    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;

    // Direct turn under registration A (soon to be replaced).
    let env_a_dm = make_envelope(
        &reg_a,
        "a:1dm-ada",
        now,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "a:1dm-ada",
                "m-a-dm",
                "oid-ada",
                true,
                &reg_a,
                &env_a_dm,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );

    // Switch to registration B and deliver ONLY a shared group chat turn under B.
    write_teams_home(
        &home,
        &acme,
        TeamsHomeSpec {
            ingress_url: "https://ingress.example.test",
            tenant_id: TENANT_A,
            app_id: APP_B,
            session_scope: None,
        },
    )?;
    let reg_b = reg_for(TENANT_A, APP_B);
    let env_b_shared = make_envelope(
        &reg_b,
        "19:group@thread.v2",
        now + SignedDuration::from_mins(1),
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:group@thread.v2",
                "m-b-shared",
                "oid-ada",
                false,
                &reg_b,
                &env_b_shared,
                now + SignedDuration::from_mins(1),
            ),
            now + SignedDuration::from_mins(1),
        )?,
        KeyedOutcome::Ack
    );

    // Neither the former registration's chat nor the shared one is named: the
    // connector finds the recipient's own personal chat, or refuses.
    send_sign_in_dm(&home, &rec_id, "oid-ada", now)?;
    let sent = std::mem::take(&mut *rec.dms.lock().map_err(|_| std::io::Error::other("lock"))?);
    assert_eq!(sent, [("oid-ada".to_owned(), None)]);
    rec.no_personal_chat.store(true, Ordering::SeqCst);
    assert!(send_sign_in_dm(&home, &rec_id, "oid-ada", now).is_err());
    Ok(())
}

#[test]
fn sign_in_dm_selects_latest_direct_turn_destination() -> TestResult {
    let (_root, home, _acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, rec) = register_recorder();
    let reg = reg_for(TENANT_A, APP_A);
    let adapter = new_adapter();
    let t1: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let t2: Timestamp = "2026-12-01T10:10:00Z".parse()?;
    let env_1 = make_envelope(
        &reg,
        "a:1dm-ada",
        t1,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    let env_2 = make_envelope(
        &reg,
        "a:1dm-ada",
        t2,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/amer/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming("a:1dm-ada", "m-dm-1", "oid-ada", true, &reg, &env_1, t1),
            t1,
        )?,
        KeyedOutcome::Ack
    );
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming("a:1dm-ada", "m-dm-2", "oid-ada", true, &reg, &env_2, t2),
            t2,
        )?,
        KeyedOutcome::Ack
    );

    send_sign_in_dm(&home, &rec_id, "oid-ada", t2).map_err(std::io::Error::other)?;
    let dms = rec.dms.lock().map_err(|_| std::io::Error::other("lock"))?;
    assert_eq!(dms.len(), 1);
    assert_eq!(dms[0].0, "oid-ada");
    assert_eq!(dms[0].1.as_deref(), Some(env_2.as_str()));
    Ok(())
}

#[test]
fn sign_in_dm_refuses_ambiguous_personal_destination_tie() -> TestResult {
    let (_root, home, _acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, rec) = register_recorder();
    let reg = reg_for(TENANT_A, APP_A);
    let adapter = new_adapter();
    let t: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let env_a = make_envelope(
        &reg,
        "a:1dm-ada",
        t,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    let env_b = make_envelope(
        &reg,
        "a:1dm-ada",
        t,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/amer/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming("a:1dm-ada", "m-tie-1", "oid-ada", true, &reg, &env_a, t),
            t,
        )?,
        KeyedOutcome::Ack
    );
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming("a:1dm-ada", "m-tie-2", "oid-ada", true, &reg, &env_b, t),
            t,
        )?,
        KeyedOutcome::Ack
    );

    let res = send_sign_in_dm(&home, &rec_id, "oid-ada", t);
    assert!(
        res.is_err(),
        "direct sign-in DM must fail closed on ambiguous personal destination tie"
    );
    assert!(
        rec.dms
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .is_empty()
    );
    Ok(())
}

static ROTATING_HOME: std::sync::OnceLock<Mutex<Option<(Home, ProjectSlug)>>> =
    std::sync::OnceLock::new();
static ROTATING_PIECES_SENT: AtomicUsize = AtomicUsize::new(0);

struct RotatingConnector;

#[async_trait]
impl Connector for RotatingConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: 12,
            working_refresh: None,
        }
    }
    async fn listen(
        &self,
        inbox: Arc<dyn Inbox>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        inbox.connected();
        let _ = shutdown.wait_for(|v| *v).await;
        Ok(())
    }
    async fn admit(&self, _: &str) -> Admission {
        Admission::NotOwn
    }
    async fn capture(
        &self,
        _: &str,
        _: &str,
        text: &str,
        _: RequestContext<'_>,
        _: &mut dyn ContextSelector,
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
        _: &str,
        _: &str,
        _: Option<&PostOrigin>,
        _: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        let count = ROTATING_PIECES_SENT.fetch_add(1, Ordering::SeqCst) + 1;
        if count == 1
            && let Some(lock) = ROTATING_HOME.get()
            && let Ok(guard) = lock.lock()
            && let Some((home, company)) = guard.as_ref()
        {
            let _ = write_teams_home(
                home,
                company,
                TeamsHomeSpec {
                    ingress_url: "https://ingress.example.test",
                    tenant_id: TENANT_A,
                    app_id: APP_B,
                    session_scope: None,
                },
            );
        }
        Ok(AnswerReceipt {
            message_id: Some(format!("msg-{count}")),
            posted_at: None,
        })
    }
    async fn turn_away(
        &self,
        _: &str,
        _: &str,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    async fn unavailable_notice(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    fn place(&self, c: &str, m: &str) -> Place {
        Place(c.to_owned(), m.to_owned())
    }
    async fn status(
        &self,
        _: &Place,
        _: Option<&str>,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
}

struct RotatingKind;
impl Kind for RotatingKind {
    fn declaration(&self) -> &'static Declaration {
        &TEAMS_DECL
    }
    fn open(
        &self,
        _: &str,
        _: &str,
        _: &Declared,
        _: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        Ok(Box::new(RotatingConnector))
    }
}

fn build_rotating_kind(
    _: instrukt_company::KindBuildContext<'_>,
) -> Result<Box<dyn Kind>, ConnectorError> {
    Ok(Box::new(RotatingKind))
}

#[test]
fn explicit_reply_stops_between_pieces_when_registration_changes_and_does_not_settle() -> TestResult
{
    let (_root, home, acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, _rec) = register_recorder();
    let reg_a = reg_for(TENANT_A, APP_A);
    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let env_a = make_envelope(
        &reg_a,
        "19:split@thread.v2",
        now,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    let adapter = new_adapter();
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "19:split@thread.v2",
                "m-split",
                "oid-ada",
                false,
                &reg_a,
                &env_a,
                now
            ),
            now,
        )?,
        KeyedOutcome::Ack
    );
    let caller = created_sessions(&adapter)[0].clone();

    ROTATING_PIECES_SENT.store(0, Ordering::SeqCst);
    {
        let cell = ROTATING_HOME.get_or_init(|| Mutex::new(None));
        *cell.lock().map_err(|_| std::io::Error::other("lock"))? =
            Some((home.clone(), acme.clone()));
    }

    let builders = [RegisteredKind {
        declaration: &TEAMS_DECL,
        build: build_rotating_kind,
    }];
    let env_lookup = |_: &str| None;
    let err = send_explicit_reply(ExplicitReply {
        home: &home,
        caller: &caller,
        adapter: adapter.as_ref(),
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &CallMeter::new(),
        requested_conversation: None,
        text: "firstpiece secondpiece 3rd",
        thread_link: false,
        now,
    })
    .err()
    .ok_or("expected registration-change refusal between reply pieces")?;
    assert!(matches!(err, ConversationError::Refused(_)));
    insta::assert_snapshot!(
        "explicit-reply-registration-changed-refusal",
        err.to_string()
    );
    assert_eq!(
        ROTATING_PIECES_SENT.load(Ordering::SeqCst),
        1,
        "must stop immediately before posting piece 2"
    );

    let admitted = instrukt_core::config::Admitted::load(&home)?.generation;
    let status = instrukt_company::conversations::status_at(&home, now, Some(&admitted))?;
    assert!(
        status
            .conversations
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|c| c.company == "acme" && c.connector == "teams" && c.pending_messages == 1),
        "partial failed reply must NOT settle turn: {status:?}"
    );
    Ok(())
}

#[test]
fn thread_link_goes_only_to_the_administrators_verified_personal_conversation() -> TestResult {
    let (_root, home, _acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, rec) = register_recorder();
    rec.administrator.store(true, Ordering::SeqCst);
    let reg = reg_for(TENANT_A, APP_A);
    let adapter = Arc::new(FakeRuntimeAdapter::new(FakeRuntimeConfig {
        thread_link: Some("https://example.test/threads/1".into()),
        ..FakeRuntimeConfig::default()
    }));
    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let deliver = |conversation: &str, is_direct: bool| -> Result<String, Box<dyn Error>> {
        let reference = make_envelope(
            &reg,
            conversation,
            now,
            r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
        )?;
        let message = make_incoming(
            conversation,
            "m-1",
            "oid-ada",
            is_direct,
            &reg,
            &reference,
            now,
        );
        deliver_incoming(&home, &rec_id, Arc::clone(&adapter), message, now)?;
        Ok(reference)
    };
    let shared = deliver("19:group@thread.v2", false)?;
    let session = created_sessions(&adapter)[0].clone();
    let input = adapter.created_command_ids.lock().unwrap()[0].clone();
    let answer_with_link = || {
        let mut running = adapter.read_state(&session)?;
        running.lifecycle = instrukt_runner::runtime::ThreadLifecycle::from_observation(
            instrukt_runner::runtime::SessionState::Running,
            instrukt_runner::runtime::Presence::Present,
            Some(instrukt_runner::runtime::ActiveTurn {
                run_id: instrukt_core::ids::RunId::parse("run-1")?,
                input_id: Some(instrukt_core::ids::InputId::parse(&input)?),
                continues: None,
                started_at: now,
                opening_input: instrukt_runner::runtime::OpeningInput::Unavailable,
                typed: Vec::new(),
            }),
        )?;
        *adapter.override_thread.lock().unwrap() = Some(running);
        let sent = send_explicit_reply(ExplicitReply {
            home: &home,
            caller: &session,
            adapter: adapter.as_ref(),
            builders: &reply_builders(),
            env_lookup: &|key| (key == "TEST_RECORDER_ID").then(|| rec_id.clone()),
            meter: &CallMeter::new(),
            requested_conversation: None,
            text: "I sent you the link.",
            thread_link: true,
            now,
        });
        *adapter.override_thread.lock().unwrap() = None;
        Ok::<_, Box<dyn Error>>(sent)
    };

    rec.no_personal_chat.store(true, Ordering::SeqCst);
    let refused = answer_with_link()?
        .err()
        .ok_or("expected a refusal without a personal conversation")?;
    insta::assert_snapshot!(refused.to_string(), @"conversation: nothing was posted: the private message with the thread link was not sent: the app is not installed for them");
    assert!(rec.dms.lock().unwrap().is_empty());
    assert!(rec.answers.lock().unwrap().is_empty());

    let personal = deliver("a:1dm-ada", true)?;
    answer_with_link()??;
    assert_eq!(
        *rec.dms.lock().unwrap(),
        [("oid-ada".to_owned(), Some(personal))]
    );
    assert_eq!(
        *rec.answers.lock().unwrap(),
        [(
            "19:group@thread.v2".to_owned(),
            "I sent you the link.".to_owned(),
            Some(shared)
        )]
    );
    Ok(())
}
