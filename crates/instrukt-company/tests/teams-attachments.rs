//! Integration tests exercising `instrukt-company`'s public `Ports` conversation
//! handler end-to-end with the real `instrukt-connector-teams` connector and a
//! loopback Microsoft/transcription stand-in server:
//! - Shared group-chat file delivery to the runtime adapter.
//! - Denied file omission with zero content reads and explicit prompt notice.
//! - Voice note transcription via `OpenAiTranscriber` into the member prompt.
//! - Untranscribable voice degradation without failing the turn.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use instrukt_company::RegisteredKind;
use instrukt_company::conversations::{InboundConversationMessage, Ports};
use instrukt_connector::{
    Attachment, CallMode, ConnectorError, Incoming, Kind, ReplyReferenceEnvelope,
    canonical_registration,
};
use instrukt_connector_teams::{
    API_URL_SETTING, LOOPBACK_TARGET_HOST_HEADER, TEAMS, TEAMS_DECLARATION, TeamsDestination,
    TeamsEndpoint, TeamsKind, TeamsTarget,
};
use instrukt_core::config::{
    Admitted, AgentSelection, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Current, Env,
    GLOBAL_SCHEMA_VERSION, NativeCapabilities, RuntimeDeclaration, TurnFileLimits,
    install_connector_declarations, install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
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
use jiff::Timestamp;
use serde_json::json;
use tiny_http::{Header, Response, Server};
use tokio::sync::{mpsc, watch};

struct NoopPublisher;
impl ConversationPublisher for NoopPublisher {
    fn publish(&self, _: &str, _: Vec<u8>) -> Result<(), String> {
        Ok(())
    }
}

type TestResult = Result<(), Box<dyn Error>>;

const INGRESS_ID: &str = "0123456789abcdef0123456789abcdef";
const TENANT_ID: &str = "11111111-1111-4111-8111-111111111111";
const APP_ID: &str = "22222222-2222-4222-8222-222222222222";
const USER_ADA: &str = "33333333-3333-4333-8333-333333333333";
const USER_BRAM: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
const SERVICE_URL: &str = "https://smba.trafficmanager.net/emea/";

static TEST_LIMITS: TurnFileLimits = TurnFileLimits {
    min_bytes: 1,
    max_bytes: 10 * 1024 * 1024,
    max_files: 10,
    max_name_units: 256,
    max_media_type_units: 128,
    media_type_totals: &[],
};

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
    turn_files: Some(TEST_LIMITS),
    shipped_yaml: "",
    legacy_history_normalizer: None,
};
static TEST_RUNTIMES: [&RuntimeDeclaration; 1] = [&TEST_RUNTIME];
static TEST_CONNECTORS: [&instrukt_connector::Declaration; 1] = [&TEAMS_DECLARATION];

fn install_declarations() {
    install_runtime_declarations(&TEST_RUNTIMES);
    install_connector_declarations(&TEST_CONNECTORS);
}

#[derive(Clone, Copy)]
enum GraphAttachmentMode {
    Shared,
    Denied,
    Voice,
}

struct MockMicrosoftServer {
    base_url: String,
    denied_content_hits: Arc<AtomicUsize>,
    denied_permissions_hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockMicrosoftServer {
    fn start(
        mode: GraphAttachmentMode,
        transcription_reply: (u16, String),
    ) -> Result<Self, Box<dyn Error>> {
        let server =
            Server::http("127.0.0.1:0").map_err(|e| std::io::Error::other(e.to_string()))?;
        let base_url = format!("http://{}", server.server_addr());
        let denied_content_hits = Arc::new(AtomicUsize::new(0));
        let denied_permissions_hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let bg_hits = Arc::clone(&denied_content_hits);
        let bg_perm_hits = Arc::clone(&denied_permissions_hits);
        let bg_stop = Arc::clone(&stop);

        let handle = std::thread::spawn(move || {
            while !bg_stop.load(Ordering::Relaxed) {
                let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(25)) else {
                    continue;
                };
                let url = req.url().to_owned();
                let path = url.split('?').next().unwrap_or(&url);
                let mut host = String::new();
                for h in req.headers() {
                    if h.field
                        .as_str()
                        .as_str()
                        .eq_ignore_ascii_case(LOOPBACK_TARGET_HOST_HEADER)
                    {
                        host = h.value.as_str().to_owned();
                    }
                }
                let mut discard = Vec::new();
                let _ = req.as_reader().read_to_end(&mut discard);

                let (status, ct, body): (u16, &str, Vec<u8>) = if url
                    .ends_with("/audio/transcriptions")
                {
                    (
                        transcription_reply.0,
                        "application/json",
                        transcription_reply.1.as_bytes().to_vec(),
                    )
                } else if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token")
                {
                    (
                        200,
                        "application/json",
                        json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok"})
                            .to_string()
                            .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && url.starts_with(&format!("/v1.0/users/{USER_ADA}"))
                    && !url.contains("/drive")
                {
                    (
                        200,
                        "application/json",
                        json!({
                            "id": USER_ADA,
                            "userType": "Member",
                            "accountEnabled": true,
                            "displayName": "Ada Lovelace",
                            "mail": "ada@acme.example"
                        })
                        .to_string()
                        .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && url.starts_with("/v1.0/chats/19%3Agroup%40thread.v2/messages")
                {
                    let graph_atts = match mode {
                        GraphAttachmentMode::Shared => json!([{
                            "id": "item-ok",
                            "contentType": "reference",
                            "name": "shared-plan.pdf",
                            "contentUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/shared-plan.pdf"
                        }]),
                        GraphAttachmentMode::Denied => json!([{
                            "id": "item-denied",
                            "contentType": "reference",
                            "name": "private-notes.pdf",
                            "contentUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/private-notes.pdf"
                        }]),
                        GraphAttachmentMode::Voice => json!([]),
                    };
                    (
                        200,
                        "application/json",
                        json!({
                            "value": [{
                                "id": "msg-1",
                                "chatId": "19:group@thread.v2",
                                "messageType": "message",
                                "createdDateTime": "2026-12-10T10:00:00Z",
                                "from": {"user": {"id": USER_ADA, "displayName": "Ada Lovelace"}},
                                "body": {"contentType": "html", "content": "<p><at id=\"0\">Office</at> Please review</p>"},
                                "mentions": [{
                                    "id": 0,
                                    "mentionText": "Office",
                                    "mentioned": {"application": {"id": APP_ID, "applicationIdentityType": "bot"}}
                                }],
                                "attachments": graph_atts
                            }]
                        })
                        .to_string()
                        .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && path.contains("/chats/")
                    && path.ends_with("/members")
                {
                    (
                        200,
                        "application/json",
                        json!({
                            "value": [
                                {"id": "m-1", "userId": USER_ADA, "tenantId": TENANT_ID},
                                {"id": "m-2", "userId": USER_BRAM, "tenantId": TENANT_ID}
                            ]
                        })
                        .to_string()
                        .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && path == format!("/v1.0/users/{USER_ADA}/drive")
                {
                    (
                        200,
                        "application/json",
                        json!({"id": "drive-ada", "driveType": "business"})
                            .to_string()
                            .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && path == "/v1.0/drives/drive-ada/items/item-ok"
                {
                    (
                        200,
                        "application/json",
                        json!({
                            "id": "item-ok",
                            "name": "shared-plan.pdf",
                            "eTag": "\"e1\"",
                            "size": 14,
                            "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/shared-plan.pdf",
                            "file": {"mimeType": "application/pdf"},
                            "parentReference": {"driveId": "drive-ada"}
                        })
                        .to_string()
                        .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && path == "/v1.0/drives/drive-ada/items/item-ok/permissions"
                {
                    (
                        200,
                        "application/json",
                        json!({
                            "value": [
                                {"id": "p1", "roles": ["read"], "grantedToV2": {"user": {"id": USER_ADA}}},
                                {"id": "p2", "roles": ["read"], "grantedToV2": {"user": {"id": USER_BRAM}}}
                            ]
                        })
                        .to_string()
                        .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && path == "/v1.0/drives/drive-ada/items/item-ok/content"
                {
                    (200, "application/pdf", b"%PDF-SHARED-OK".to_vec())
                } else if host == "graph.microsoft.com"
                    && path == "/v1.0/drives/drive-ada/items/item-denied"
                {
                    (
                        200,
                        "application/json",
                        json!({
                            "id": "item-denied",
                            "name": "private-notes.pdf",
                            "eTag": "\"e2\"",
                            "size": 20,
                            "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/private-notes.pdf",
                            "file": {"mimeType": "application/pdf"},
                            "parentReference": {"driveId": "drive-ada"}
                        })
                        .to_string()
                        .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && path == "/v1.0/drives/drive-ada/items/item-denied/permissions"
                {
                    bg_perm_hits.fetch_add(1, Ordering::SeqCst);
                    (
                        200,
                        "application/json",
                        json!({
                            "value": [{"id": "p1", "roles": ["read"], "grantedToV2": {"user": {"id": USER_ADA}}}]
                        })
                        .to_string()
                        .into_bytes(),
                    )
                } else if host == "graph.microsoft.com"
                    && path == "/v1.0/drives/drive-ada/items/item-denied/content"
                {
                    bg_hits.fetch_add(1, Ordering::SeqCst);
                    (200, "application/pdf", b"%PDF-SECRET-DENIED".to_vec())
                } else if host == "smba.trafficmanager.net"
                    && path.contains("/v3/attachments/voice-1/views/original")
                {
                    (200, "audio/ogg", b"OGG-VOICE-PAYLOAD".to_vec())
                } else {
                    (
                        404,
                        "application/json",
                        json!({"error": "not found"}).to_string().into_bytes(),
                    )
                };

                let mut resp = Response::from_data(body).with_status_code(status);
                if let Ok(h) = Header::from_bytes("Content-Type", ct) {
                    resp.add_header(h);
                }
                let _ = req.respond(resp);
            }
        });

        Ok(Self {
            base_url,
            denied_content_hits,
            denied_permissions_hits,
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for MockMicrosoftServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct CapturedTurn {
    prompt: String,
    files: Vec<TurnFile>,
}

struct RecordingAdapter {
    captured: Arc<Mutex<Vec<CapturedTurn>>>,
    shutdown_tx: watch::Sender<bool>,
}

impl CallerIdentityLookup for RecordingAdapter {
    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }
    fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
        None
    }
}

impl RuntimeAdapter for RecordingAdapter {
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
        Ok(request.clone())
    }
    fn accepted_start(&self, _: &RuntimeStart) -> Result<bool, RuntimeError> {
        Ok(true)
    }
    fn create_thread(
        &self,
        start: &RuntimeStart,
        files: &[TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        if let Ok(mut list) = self.captured.lock() {
            list.push(CapturedTurn {
                prompt: start.brief.clone(),
                files: files.to_vec(),
            });
        }
        let _ = self.shutdown_tx.send(true);
        "t3:sess-teams-att"
            .parse()
            .map_err(|err| RuntimeError::Refused(format!("{err}")))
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
        _: &SessionRef,
        _: &str,
        _: &str,
        _: &[TurnFile],
        before_frame: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        before_frame().map_err(DispatchError::BeforeFrame)?;
        Ok(())
    }
    fn send(&self, _: &SessionRef, _: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
        Ok(Thread {
            session: session.clone(),
            project_id: None,
            title: Some("Acme".into()),
            semantic_key: None,
            lifecycle: ThreadLifecycle::from_observation(
                SessionState::Running,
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
            native_status: SessionState::Running.as_str().to_owned(),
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

fn build_teams_kind(
    lookup: &dyn Fn(&str) -> Option<String>,
    gate: Gate,
    meter: CallMeter,
    caller: &str,
    mode: CallMode,
) -> Result<Box<dyn Kind>, ConnectorError> {
    let endpoint = TeamsEndpoint::from_lookup_metered(lookup, gate, meter, caller, mode)?;
    Ok(Box::new(TeamsKind::new(endpoint)))
}

fn deliver_group_turn(
    mode: GraphAttachmentMode,
    transcription_reply: (u16, String),
    incoming_attachments: Vec<Attachment>,
) -> Result<(CapturedTurn, usize, usize), Box<dyn Error>> {
    install_declarations();
    let mock = MockMicrosoftServer::start(mode, transcription_reply)?;
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;

    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    let acme = ProjectSlug::parse("acme")?;
    let company_dir = home.company_dir(&acme);
    fsx::create_dir_all(home.state_dir())?;
    fsx::create_dir_all(&company_dir)?;
    fsx::write(home.machine_id_file(), format!("{INGRESS_ID}\n"))?;
    fsx::write(
        home.global_config(),
        format!(
            concat!(
                "schema_version: {v}\n",
                "runner:\n",
                "  runtime: t3\n",
                "nats:\n",
                "  local:\n",
                "    url: nats://127.0.0.1:4222\n",
                "llm:\n",
                "  transcription:\n",
                "    url: '{stt_url}'\n",
                "    model: 'whisper-1'\n",
                "    timeout: 15\n",
                "ingress:\n",
                "  computer: '{ingress}'\n",
                "  port: 8787\n",
                "  url: 'https://ingress.example.test'\n",
                "  conversations:\n",
                "    route_teams_1:\n",
                "      kind: teams\n",
                "      computer: '{ingress}'\n",
                "      company: acme\n",
                "      connector: teams\n",
                "      registration:\n",
                "        tenant_id: '{tenant}'\n",
                "        app_id: '{app}'\n",
            ),
            v = GLOBAL_SCHEMA_VERSION,
            stt_url = mock.base_url,
            ingress = INGRESS_ID,
            tenant = TENANT_ID,
            app = APP_ID,
        ),
    )?;
    fsx::write(
        company_dir.join(COMPANY_DOCUMENT),
        format!(
            concat!(
                "schema_version: {v}\n",
                "company: acme\n",
                "connectors:\n",
                "  teams:\n",
                "    kind: teams\n",
                "    handle: '@office'\n",
                "    tenant_id: '{tenant}'\n",
                "    app_id: '{app}'\n",
                "    app_secret: '${{TEAMS_APP_SECRET}}'\n",
            ),
            v = COMPANY_SCHEMA_VERSION,
            tenant = TENANT_ID,
            app = APP_ID,
        ),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fsx::atomic_write_with_permissions(
            &company_dir.join("secrets.env"),
            b"TEAMS_APP_SECRET=test-secret\n",
            std::fs::Permissions::from_mode(0o600),
        )?;
    }
    git::run(&company_dir, ["init", "--quiet", "--initial-branch=main"])?;
    git::run(&company_dir, ["config", "user.email", "test@example.com"])?;
    git::run(&company_dir, ["config", "user.name", "Test"])?;
    git::run(&company_dir, ["add", COMPANY_DOCUMENT])?;
    git::run(&company_dir, ["commit", "--quiet", "-m", "init"])?;
    fsx::write(
        home.index_file(),
        "schema_version: 3\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n",
    )?;

    let candidate = Admitted::load(&home)?;
    assert!(
        candidate.complete,
        "admitted generation must be complete: {:?}",
        candidate.findings
    );
    let current = Current::new(candidate.generation);

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let captured = Arc::new(Mutex::new(Vec::new()));
    let adapter: Arc<dyn RuntimeAdapter> = Arc::new(RecordingAdapter {
        captured: Arc::clone(&captured),
        shutdown_tx,
    });
    let runtimes = RuntimeRegistry::new().with(Arc::new(StubRuntimeFactory { adapter }));

    let env = Env::from_pairs([(API_URL_SETTING, mock.base_url.as_str())]);
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);
    let ports = Ports::new(
        vec![RegisteredKind {
            declaration: &TEAMS_DECLARATION,
            build: build_teams_kind,
        }],
        CallMeter::new(),
    );
    let (supervise_tx, _supervise_rx) = mpsc::channel(4);
    let mut supervision = ports.start(CompanyStart {
        home: &home,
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

    let mut reg_map = BTreeMap::new();
    reg_map.insert("tenant_id".to_owned(), TENANT_ID.to_owned());
    reg_map.insert("app_id".to_owned(), APP_ID.to_owned());
    let reg = canonical_registration(TEAMS, &reg_map);
    let dest = TeamsDestination {
        service_url: SERVICE_URL.trim_end_matches('/').to_owned(),
        target: TeamsTarget::GroupChat {
            chat_id: "19:group@thread.v2".to_owned(),
        },
        reply_to_activity_id: "msg-1".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        tenant_id: TENANT_ID.to_owned(),
    };
    let reply_ref = serde_json::to_string(&ReplyReferenceEnvelope {
        version: 1,
        registration: reg.clone(),
        conversation: "19:group@thread.v2".to_owned(),
        activity_at: now,
        destination: serde_json::to_string(&dest)?,
    })?;

    let wire = InboundConversationMessage {
        company: "acme".to_owned(),
        incoming: Incoming {
            connector: "teams".to_owned(),
            conversation: "19:group@thread.v2".to_owned(),
            message: "msg-1".to_owned(),
            sender: USER_ADA.to_owned(),
            written_at: now,
            text: "Please review".to_owned(),
            is_direct: false,
            thread: None,
            attachments: incoming_attachments,
            registration: Some(reg),
            reply_reference: Some(reply_ref),
        },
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
    let outcome = rt.block_on(handler.handle(delivery, shutdown_rx));
    drop(handler);
    drop(supervision);
    assert!(
        matches!(outcome, KeyedOutcome::Ack | KeyedOutcome::Interrupted),
        "unexpected handler outcome: {outcome:?}"
    );

    let denied_hits = mock.denied_content_hits.load(Ordering::SeqCst);
    let denied_perm_hits = mock.denied_permissions_hits.load(Ordering::SeqCst);
    let mut turns = captured
        .lock()
        .map_err(|_| std::io::Error::other("lock poisoned"))?;
    let turn = turns.pop().ok_or("expected runtime turn creation")?;
    Ok((turn, denied_hits, denied_perm_hits))
}

fn normalize_prompt(prompt: &str) -> String {
    let start = prompt.find("[Member (").unwrap_or(0);
    let mut out = String::new();
    for line in prompt[start..].lines() {
        if line.starts_with("[Member (") {
            out.push_str("[Member (<normalized>)]\n");
        } else if line.starts_with("[/Member (") {
            out.push_str("[/Member (<normalized>)]\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[test]
fn teams_attachment_pipeline_delivers_shared_file_to_runtime() -> TestResult {
    let (turn, _, _) = deliver_group_turn(
        GraphAttachmentMode::Shared,
        (200, json!({"text": "unused"}).to_string()),
        Vec::new(),
    )?;
    assert_eq!(turn.files.len(), 1, "prompt was:\n{}", turn.prompt);
    assert_eq!(turn.files[0].name, "shared-plan.pdf");
    assert_eq!(turn.files[0].media_type, "application/pdf");
    assert_eq!(turn.files[0].bytes.as_ref(), b"%PDF-SHARED-OK");
    Ok(())
}

#[test]
fn teams_attachment_pipeline_omits_denied_file_without_content_read() -> TestResult {
    let (turn, denied_hits, denied_perm_hits) = deliver_group_turn(
        GraphAttachmentMode::Denied,
        (200, json!({"text": "unused"}).to_string()),
        Vec::new(),
    )?;
    assert!(
        denied_perm_hits > 0,
        "permissions check must run before denial"
    );
    assert_eq!(denied_hits, 0);
    assert!(turn.files.is_empty());
    insta::assert_snapshot!(
        "teams-denied-attachment-prompt",
        normalize_prompt(&turn.prompt)
    );
    Ok(())
}

#[test]
fn teams_attachment_pipeline_transcribes_voice_attachment_into_member_prompt() -> TestResult {
    let (turn, _, _) = deliver_group_turn(
        GraphAttachmentMode::Voice,
        (200, json!({"text": "Approve the Q4 budget"}).to_string()),
        vec![Attachment {
            id: "voice-1".to_owned(),
            name: "voice-note.ogg".to_owned(),
            media_type: "audio/ogg".to_owned(),
            size: None,
            locator: Some("teams-media:voice-1".to_owned()),
        }],
    )?;
    assert!(turn.files.is_empty());
    insta::assert_snapshot!(
        "teams-transcribed-voice-prompt",
        normalize_prompt(&turn.prompt)
    );
    Ok(())
}

#[test]
fn teams_attachment_pipeline_degrades_untranscribable_voice_without_failing_turn() -> TestResult {
    let (turn, _, _) = deliver_group_turn(
        GraphAttachmentMode::Voice,
        (400, json!({"error": "unsupported codec"}).to_string()),
        vec![Attachment {
            id: "voice-1".to_owned(),
            name: "voice-note.ogg".to_owned(),
            media_type: "audio/ogg".to_owned(),
            size: None,
            locator: Some("teams-media:voice-1".to_owned()),
        }],
    )?;
    assert!(turn.files.is_empty());
    insta::assert_snapshot!(
        "teams-degraded-voice-prompt",
        normalize_prompt(&turn.prompt)
    );
    Ok(())
}
