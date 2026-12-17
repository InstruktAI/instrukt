//! Integration tests exercising `instrukt-company`'s existing public surfaces
//! (`Ports`, `CompanyPorts`, `send_explicit_reply`, `prune_settled_turns`) for
//! push-connector registration partitioning, route withholding, persisted reply
//! destination resolution, private sign-in DM targeting, and per-piece
//! registration re-verification.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use instrukt_company::RegisteredKind;
use instrukt_company::conversations::{
    ConversationError, ExplicitReply, InboundConversationMessage, MAX_SETTLED_TURNS_PER_BINDING,
    Ports, prune_settled_turns, send_explicit_reply,
};
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CallMode, CapturedSource, Connector, ConnectorError,
    ContextSelector, Declaration, Declared, DirectMessageError, DirectMessageReceipt, Field,
    IdentifierFormat, Inbox, Incoming, Kind, Limits, PermissionCheck, Place, PostOrigin,
    ReplyReferenceEnvelope, RequestContext, Rule, SecretResolver, Sender, Transport,
    canonical_registration,
};
use instrukt_core::config::{
    Admitted, AgentSelection, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Current, Env,
    GLOBAL_SCHEMA_VERSION, NativeCapabilities, RuntimeDeclaration, install_connector_declarations,
    install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_core::state_db::rusqlite::params;
use instrukt_core::state_db::{StateDb, StateDbError};
use instrukt_outside::{CallMeter, Gate};
use instrukt_runner::consumers::{KeyedDelivery, KeyedOutcome};
use instrukt_runner::interfaces::{
    CompanyPorts, CompanyStart, ConversationConsumerContext, ConversationPublisher,
};
use instrukt_runner::runtime::{
    Capability, Conversation as RuntimeConversation, DeliveryRealization, DispatchError,
    ExecutionRootMode, ExecutionRootStatus, Presence, ProviderSnapshot, RuntimeAdapter,
    RuntimeError, RuntimeFactory, RuntimeRegistry, RuntimeStart, SelectionOperation, SendEvidence,
    SessionState, Thread, ThreadLifecycle, TurnFile,
};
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
        git::run(&company_dir, ["init", "--quiet", "--initial-branch=main"])?;
        git::run(&company_dir, ["config", "user.email", "test@example.com"])?;
        git::run(&company_dir, ["config", "user.name", "Test"])?;
    }
    git::run(&company_dir, ["add", COMPANY_DOCUMENT])?;
    let staged = git::run(&company_dir, ["diff", "--cached", "--name-only"])?;
    if !staged.trim().is_empty() {
        git::run(&company_dir, ["commit", "--quiet", "-m", "update company"])?;
    }
    fsx::write(
        home.index_file(),
        "schema_version: 3\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n",
    )?;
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
            is_admin: false,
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
    lookup: &dyn Fn(&str) -> Option<String>,
    _: Gate,
    _: CallMeter,
    _: &str,
    _: CallMode,
) -> Result<Box<dyn Kind>, ConnectorError> {
    Ok(Box::new(RecordingTeamsKind {
        recorder: lookup_recorder(lookup("TEST_RECORDER_ID")),
    }))
}

struct NoopPublisher;
impl ConversationPublisher for NoopPublisher {
    fn publish(&self, _: &str, _: Vec<u8>) -> Result<(), String> {
        Ok(())
    }
}

struct MultiSessionAdapter {
    next_id: AtomicUsize,
    created: Mutex<Vec<SessionRef>>,
    keys: Mutex<std::collections::HashMap<SessionRef, String>>,
    sent: Mutex<Vec<(SessionRef, String)>>,
    on_dispatched: Mutex<Option<watch::Sender<bool>>>,
}

impl MultiSessionAdapter {
    fn new() -> Self {
        Self {
            next_id: AtomicUsize::new(1),
            created: Mutex::new(Vec::new()),
            keys: Mutex::new(std::collections::HashMap::new()),
            sent: Mutex::new(Vec::new()),
            on_dispatched: Mutex::new(None),
        }
    }

    fn set_shutdown_on_dispatch(&self, tx: watch::Sender<bool>) {
        if let Ok(mut guard) = self.on_dispatched.lock() {
            *guard = Some(tx);
        }
    }

    fn signal_dispatched(&self) {
        if let Ok(guard) = self.on_dispatched.lock()
            && let Some(tx) = guard.as_ref()
        {
            let _ = tx.send(true);
        }
    }

    fn created_sessions(&self) -> Vec<SessionRef> {
        self.created.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl CallerIdentityLookup for MultiSessionAdapter {
    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }
    fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
        None
    }
}

impl RuntimeAdapter for MultiSessionAdapter {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn provider_snapshot(&self, _: &Home) -> Result<ProviderSnapshot, RuntimeError> {
        Err(RuntimeError::Refused("stub".into()))
    }
    fn selection_realization(&self, _: SelectionOperation) -> String {
        String::new()
    }
    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
        selection.clone()
    }
    fn launch_scope(&self, _: &Home) -> String {
        String::new()
    }
    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        _: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError> {
        let mut out = request.clone();
        if let Some(native) = out.native_launch.as_mut() {
            native.project_id = "proj-1".into();
        }
        Ok(out)
    }
    fn accepted_start(&self, _: &RuntimeStart) -> Result<bool, RuntimeError> {
        Ok(false)
    }
    fn create_thread(
        &self,
        request: &RuntimeStart,
        _: &[TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        let raw_id = match request.native_launch.as_ref() {
            Some(native) => format!("t3:{}", native.thread_id),
            None => {
                let id = self.next_id.fetch_add(1, Ordering::SeqCst);
                format!("t3:sess-{id}")
            }
        };
        let session: SessionRef = raw_id
            .parse()
            .map_err(|err| RuntimeError::Refused(format!("{err}")))?;
        if let Ok(mut list) = self.created.lock() {
            list.push(session.clone());
        }
        if let Ok(mut map) = self.keys.lock() {
            map.insert(session.clone(), request.key.clone());
        }
        self.signal_dispatched();
        Ok(session)
    }
    fn verify_start(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn verify_placement(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn verify_thread_project(
        &self,
        _: &Path,
        _: &Thread,
        _: Option<&str>,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn execution_root(
        &self,
        _: &Path,
        _: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, RuntimeError> {
        Ok(ExecutionRootStatus {
            project_id: Some("proj-1".into()),
            created: false,
        })
    }
    fn delivery_realization(&self) -> DeliveryRealization {
        DeliveryRealization::Queued
    }
    fn supports(&self, _: Capability) -> bool {
        true
    }
    fn observe_send(
        &self,
        _: &SessionRef,
        _: &str,
        _: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError> {
        Ok(SendEvidence::Unresolved)
    }
    fn list(&self, _: &Path) -> Result<Vec<Thread>, RuntimeError> {
        Ok(Vec::new())
    }
    fn dispatch_send(
        &self,
        session: &SessionRef,
        _: &str,
        message: &str,
        _: &[TurnFile],
        before_frame: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        before_frame().map_err(DispatchError::BeforeFrame)?;
        if let Ok(mut list) = self.sent.lock() {
            list.push((session.clone(), message.to_owned()));
        }
        self.signal_dispatched();
        Ok(())
    }
    fn send(&self, _: &SessionRef, _: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
        let semantic_key = self
            .keys
            .lock()
            .ok()
            .and_then(|map| map.get(session).cloned());
        Ok(Thread {
            session: session.clone(),
            project_id: Some("proj-1".into()),
            title: Some("Acme".into()),
            semantic_key,
            lifecycle: ThreadLifecycle::from_observation(
                SessionState::InputReady,
                Presence::Present,
                None,
            )
            .map_err(|err| RuntimeError::Refused(err.to_string()))?,
            branch: None,
            worktree: None,
            provider: None,
            model: None,
            interrupted: false,
            settled: false,
            settled_at: None,
            native_status: SessionState::InputReady.as_str().to_owned(),
            run_id: Some("run-1".to_owned()),
            recent_turns: Vec::new(),
            activity: None,
            native_details: serde_json::Value::Null,
        })
    }
    fn read_state_within(&self, session: &SessionRef, _: Duration) -> Result<Thread, RuntimeError> {
        self.read_state(session)
    }
    fn read_conversation(&self, session: &SessionRef) -> Result<RuntimeConversation, RuntimeError> {
        Ok(RuntimeConversation {
            session: session.clone(),
            messages: Vec::new(),
            limit: 0,
            bounded: false,
        })
    }
    fn send_certainly_rejected(&self, _: &SessionRef, _: &RuntimeError) -> bool {
        false
    }
}

struct StubRuntimeFactory {
    adapter: Arc<dyn RuntimeAdapter>,
}

impl RuntimeFactory for StubRuntimeFactory {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn create(&self, _: &Env) -> Arc<dyn RuntimeAdapter> {
        Arc::clone(&self.adapter)
    }
}

fn deliver_incoming(
    home: &Home,
    rec_id: &str,
    adapter: Arc<MultiSessionAdapter>,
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
    adapter.set_shutdown_on_dispatch(tx);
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
        written_at: now,
        text: "Hello".to_owned(),
        is_direct,
        thread: None,
        attachments: Vec::new(),
        registration: Some(reg.to_owned()),
        reply_reference: Some(reply_ref.to_owned()),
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
        now,
    })
}

fn insert_open_sign_in(home: &Home, digest: &str, recipient: &str, now: Timestamp) -> TestResult {
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    let created = now.to_string();
    let expires = (now + SignedDuration::from_mins(10)).to_string();
    db.write::<_, StateDbError>(|tx| {
        tx.execute(
            "INSERT INTO mcp_sign_ins(state_digest,company,person,server,return_id,resource,scopes,generation,connector,conversation,message,recipient,code_verifier,nonce,link,created_at,expires_at,state)
             VALUES (?1,'acme','ada@acme.example','calendar','ret-1','https://mcp.example','read',1,'teams','a:1personal','m-1',?2,'cv','nn','https://auth.example/go',?3,?4,'open')",
            params![digest, recipient, created, expires],
        )
        .map_err(StateDbError::sqlite(&path))?;
        Ok(())
    })?;
    Ok(())
}

#[derive(Debug)]
struct SignInOutcome {
    state: String,
    link_sent_at: Option<String>,
    failure: Option<String>,
}

fn run_sign_in_worker_until_settled(
    home: &Home,
    rec_id: &str,
    digest: &str,
    now: Timestamp,
) -> Result<SignInOutcome, Box<dyn Error>> {
    let candidate = Admitted::load(home)?;
    assert!(
        candidate.complete,
        "admitted generation must be complete: {:?}",
        candidate.findings
    );
    let current = Current::new(candidate.generation);
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);
    let ports = Ports::new(reply_builders(), CallMeter::new());
    let (supervise_tx, _supervise_rx) = mpsc::channel(4);
    let env = Env::from_pairs([("TEST_RECORDER_ID", rec_id)]);
    let mut supervision = ports.start(CompanyStart {
        home,
        current: &current,
        env: &env,
        clock,
        publisher: Arc::new(NoopPublisher),
        supervise: supervise_tx,
    })?;
    supervision.check();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let db = StateDb::open(home)?;
        let row = db.conn().query_row(
            "SELECT state, link_sent_at, failure FROM mcp_sign_ins WHERE state_digest = ?1",
            [digest],
            |r| {
                Ok(SignInOutcome {
                    state: r.get(0)?,
                    link_sent_at: r.get(1)?,
                    failure: r.get(2)?,
                })
            },
        )?;
        if row.link_sent_at.is_some() || row.state != "open" {
            drop(supervision);
            return Ok(row);
        }
        if Instant::now() >= deadline {
            drop(supervision);
            return Err(format!("sign-in worker did not settle {digest}: {row:?}").into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn explicit_reply_honors_configuration_route_withholding_for_non_https_ingress() -> TestResult {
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
    let adapter = Arc::new(MultiSessionAdapter::new());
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
    let session = adapter.created_sessions()[0].clone();

    // Downgrade ingress.url to non-HTTPS while keeping route and company
    // tenant_id/app_id identical. Admitted::load withholds the route even
    // though raw field equality still matches.
    write_teams_home(
        &home,
        &acme,
        TeamsHomeSpec {
            ingress_url: "http://127.0.0.1:8787",
            tenant_id: TENANT_A,
            app_id: APP_A,
            session_scope: None,
        },
    )?;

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
    let adapter = Arc::new(MultiSessionAdapter::new());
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
    let session_a = adapter.created_sessions()[0].clone();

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
    let sessions = adapter.created_sessions();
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
    let adapter = Arc::new(MultiSessionAdapter::new());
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
    let session_a = adapter.created_sessions()[0].clone();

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
    let sessions = adapter.created_sessions();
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
    let adapter = Arc::new(MultiSessionAdapter::new());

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
    let sessions = adapter.created_sessions();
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
    let adapter = Arc::new(MultiSessionAdapter::new());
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
    let session = adapter.created_sessions()[0].clone();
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
    let adapter = Arc::new(MultiSessionAdapter::new());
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
    let session = adapter.created_sessions()[0].clone();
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
    let adapter = Arc::new(MultiSessionAdapter::new());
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

    // Seed enough old settled turns under registration A's stored conversation
    // to trigger pruning, leaving registration B's single settled turn untouched.
    let db = StateDb::open(&home)?;
    let conv_a: String = db.conn().query_row(
        "SELECT conversation FROM conversation_turns WHERE message = 'm-a-seed'",
        [],
        |r| r.get(0),
    )?;
    let conv_b: String = db.conn().query_row(
        "SELECT conversation FROM conversation_turns WHERE message = 'm-b-seed'",
        [],
        |r| r.get(0),
    )?;
    drop(db);
    assert_ne!(conv_a, conv_b);

    let prune_now: Timestamp = "2026-12-01T00:00:00Z".parse()?;
    let recent_settled = (prune_now - SignedDuration::from_hours(24)).to_string();
    let mut db = StateDb::open(&home)?;
    let path = db.path().to_path_buf();
    db.write::<_, StateDbError>(|tx| {
        tx.execute(
            "UPDATE conversation_turns SET attempt_status = 'settled', replied_at = ?1, settled_at = ?1 WHERE message = 'm-a-seed'",
            [base.to_string()],
        )
        .map_err(StateDbError::sqlite(&path))?;
        tx.execute(
            "UPDATE conversation_turns SET attempt_status = 'settled', replied_at = ?1, settled_at = ?1 WHERE message = 'm-b-seed'",
            [recent_settled],
        )
        .map_err(StateDbError::sqlite(&path))?;
        for i in 0..(MAX_SETTLED_TURNS_PER_BINDING + 2) {
            let ts = (base + SignedDuration::from_secs(i + 1)).to_string();
            tx.execute(
                "INSERT INTO conversation_turns(company,connector,conversation,message,sender,sender_name,sender_is_admin,is_direct,attempt_status,retry_count,dispatch_command_id,boundary,reply_reference,replied_at,settled_at,updated_at)
                 VALUES ('acme','teams',?1,?2,'oid-ada','Ada',0,0,'settled',0,?3,'0123456789abcdef0123456789abcdef',?4,?5,?5,?5)",
                params![conv_a, format!("m-a-{i}"), format!("cmd-a-{i}"), env_a, ts],
            )
            .map_err(StateDbError::sqlite(&path))?;
        }
        Ok(())
    })?;
    drop(db);

    let removed = prune_settled_turns(&home, prune_now)?;
    assert!(removed >= 3);

    let db = StateDb::open(&home)?;
    let b_turns: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM conversation_turns WHERE conversation = ?1",
        [&conv_b],
        |r| r.get(0),
    )?;
    assert_eq!(
        b_turns, 1,
        "registration B turns must not be pruned by registration A"
    );

    let mut pruned_flags: Vec<(String, i64)> = Vec::new();
    let mut stmt = db.conn().prepare(
        "SELECT conversation, turns_pruned FROM connected_conversations WHERE company = 'acme' AND connector = 'teams'",
    )?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        pruned_flags.push(row?);
    }
    let b_tag = conv_b
        .strip_prefix("push:")
        .and_then(|s| s.split(':').next())
        .ok_or("missing tag on conv_b")?;
    let a_tag = conv_a
        .strip_prefix("push:")
        .and_then(|s| s.split(':').next())
        .ok_or("missing tag on conv_a")?;
    let a_pruned = pruned_flags
        .iter()
        .find(|(c, _)| c.contains(a_tag))
        .map(|(_, p)| *p);
    let b_pruned = pruned_flags
        .iter()
        .find(|(c, _)| c.contains(b_tag))
        .map(|(_, p)| *p);
    assert_eq!(a_pruned, Some(1));
    assert_eq!(b_pruned, Some(0));
    Ok(())
}

#[test]
fn sign_in_dm_ignores_shared_conversations_and_other_registrations() -> TestResult {
    let (_root, home, acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, rec) = register_recorder();
    let reg_a = reg_for(TENANT_A, APP_A);
    let adapter = Arc::new(MultiSessionAdapter::new());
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

    insert_open_sign_in(&home, "digest-no-personal", "oid-ada", now)?;
    let SignInOutcome {
        state,
        link_sent_at,
        failure,
    } = run_sign_in_worker_until_settled(&home, &rec_id, "digest-no-personal", now)?;
    assert_eq!(state, "undelivered");
    assert!(link_sent_at.is_none());
    assert!(failure.is_some());
    assert!(
        rec.dms
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .is_empty()
    );
    Ok(())
}

#[test]
fn sign_in_dm_selects_latest_direct_turn_destination() -> TestResult {
    let (_root, home, _acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, rec) = register_recorder();
    let reg = reg_for(TENANT_A, APP_A);
    let adapter = Arc::new(MultiSessionAdapter::new());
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

    insert_open_sign_in(&home, "digest-latest-dm", "oid-ada", t2)?;
    let SignInOutcome {
        state,
        link_sent_at,
        ..
    } = run_sign_in_worker_until_settled(&home, &rec_id, "digest-latest-dm", t2)?;
    assert_eq!(state, "open");
    assert!(link_sent_at.is_some());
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
    let adapter = Arc::new(MultiSessionAdapter::new());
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

    insert_open_sign_in(&home, "digest-tie-dm", "oid-ada", t)?;
    let SignInOutcome {
        state,
        link_sent_at,
        failure,
    } = run_sign_in_worker_until_settled(&home, &rec_id, "digest-tie-dm", t)?;
    assert_eq!(state, "undelivered");
    assert!(link_sent_at.is_none());
    assert!(failure.is_some());
    assert!(
        rec.dms
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .is_empty()
    );
    Ok(())
}

#[test]
fn sign_in_dm_refuses_malformed_personal_reply_reference() -> TestResult {
    let (_root, home, _acme) = init_home(TENANT_A, APP_A, None)?;
    let (rec_id, rec) = register_recorder();
    let reg = reg_for(TENANT_A, APP_A);
    let adapter = Arc::new(MultiSessionAdapter::new());
    let t: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let env_good = make_envelope(
        &reg,
        "a:1dm-ada",
        t,
        r#"{"serviceUrl":"https://smba.trafficmanager.net/emea/"}"#,
    )?;
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming("a:1dm-ada", "m-good", "oid-ada", true, &reg, &env_good, t),
            t,
        )?,
        KeyedOutcome::Ack
    );
    assert_eq!(
        deliver_incoming(
            &home,
            &rec_id,
            Arc::clone(&adapter),
            make_incoming(
                "a:1dm-ada",
                "m-corrupt",
                "oid-ada",
                true,
                &reg,
                &env_good,
                t + SignedDuration::from_secs(1),
            ),
            t + SignedDuration::from_secs(1),
        )?,
        KeyedOutcome::Ack
    );

    // Corrupt one persisted personal reply_reference row in SQLite; personal
    // resolution must refuse rather than silently skipping the malformed row.
    let mut db = StateDb::open(&home)?;
    let path = db.path().to_path_buf();
    db.write::<_, StateDbError>(|tx| {
        tx.execute(
            "UPDATE conversation_turns SET reply_reference = 'not-json' WHERE message = 'm-corrupt'",
            [],
        )
        .map_err(StateDbError::sqlite(&path))?;
        Ok(())
    })?;
    drop(db);

    insert_open_sign_in(&home, "digest-malformed-dm", "oid-ada", t)?;
    let SignInOutcome {
        state,
        link_sent_at,
        failure,
    } = run_sign_in_worker_until_settled(&home, &rec_id, "digest-malformed-dm", t)?;
    assert_eq!(state, "undelivered");
    assert!(link_sent_at.is_none());
    assert!(failure.is_some());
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
    _: &dyn Fn(&str) -> Option<String>,
    _: Gate,
    _: CallMeter,
    _: &str,
    _: CallMode,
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
    let adapter = Arc::new(MultiSessionAdapter::new());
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
    let caller = adapter.created_sessions()[0].clone();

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

    let db = StateDb::open(&home)?;
    let replied_at: Option<String> = db.conn().query_row(
        "SELECT replied_at FROM conversation_turns WHERE message = 'm-split'",
        [],
        |r| r.get(0),
    )?;
    assert!(
        replied_at.is_none(),
        "partial failed reply must NOT settle turn"
    );
    Ok(())
}
