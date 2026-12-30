//! Integration tests exercising `instrukt-company`'s public `Ports` conversation
//! handler end-to-end with the real `instrukt-connector-teams` connector and a
//! loopback Microsoft/transcription stand-in server:
//! - Shared group-chat file delivery to the runtime adapter.
//! - Denied file omission with zero content reads and explicit prompt notice.
//! - Voice note transcription via `OpenAiTranscriber` into the member prompt.
//! - Untranscribable voice degradation without failing the turn.

use std::collections::BTreeMap;
use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use instrukt_company::RegisteredKind;
use instrukt_company::conversations::{InboundConversationMessage, Ports};
use instrukt_connector::{
    Attachment, ConnectorError, Incoming, Kind, ReplyReferenceEnvelope, canonical_registration,
};
use instrukt_connector_teams::{
    API_URL_SETTING, LOOPBACK_TARGET_HOST_HEADER, TEAMS, TEAMS_DECLARATION, TeamsDestination,
    TeamsEndpoint, TeamsKind, TeamsTarget,
};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Current, Env, GLOBAL_SCHEMA_VERSION,
    NativeCapabilities, RuntimeDeclaration, TurnFileLimits, install_connector_declarations,
    install_runtime_declarations,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::CallMeter;
use instrukt_runner::consumers::{KeyedDelivery, KeyedOutcome};
use instrukt_runner::interfaces::{CompanyPorts, CompanyStart, ConversationConsumerContext};
use instrukt_runner::runtime::{RuntimeAdapter, RuntimeRegistry, SessionState, TurnFile};
use instrukt_test_support::repo;
use jiff::Timestamp;
use serde_json::{Value, json};
use tiny_http::{Header, Response, Server};
use tokio::sync::{mpsc, watch};

#[path = "support/index.rs"]
mod index;
#[path = "support/publisher.rs"]
mod publisher;
#[path = "support/runtime.rs"]
mod runtime;

use publisher::NoopPublisher;
use runtime::{FakeRuntimeAdapter, FakeRuntimeConfig, StubRuntimeFactory};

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
    connector_posts: Arc<std::sync::Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockMicrosoftServer {
    fn start(
        mode: GraphAttachmentMode,
        transcription_reply: (u16, String),
        fail_connector_send: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let server =
            Server::http("127.0.0.1:0").map_err(|e| std::io::Error::other(e.to_string()))?;
        let base_url = format!("http://{}", server.server_addr());
        let denied_content_hits = Arc::new(AtomicUsize::new(0));
        let denied_permissions_hits = Arc::new(AtomicUsize::new(0));
        let connector_posts = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let bg_hits = Arc::clone(&denied_content_hits);
        let bg_perm_hits = Arc::clone(&denied_permissions_hits);
        let bg_posts = Arc::clone(&connector_posts);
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
                let mut req_body = Vec::new();
                let _ = req.as_reader().read_to_end(&mut req_body);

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
                } else if host == "smba.trafficmanager.net"
                    && path.starts_with("/emea/v3/conversations/")
                    && path.ends_with("/activities")
                {
                    let parsed: Value = serde_json::from_slice(&req_body).unwrap_or(Value::Null);
                    if parsed.get("type").and_then(Value::as_str) != Some("typing")
                        && let Ok(mut posts) = bg_posts.lock()
                    {
                        posts.push(parsed);
                    }
                    if fail_connector_send {
                        (
                            500,
                            "application/json",
                            json!({"error": "bot connector unavailable"})
                                .to_string()
                                .into_bytes(),
                        )
                    } else {
                        (
                            201,
                            "application/json",
                            json!({"id": "echo-act-1"}).to_string().into_bytes(),
                        )
                    }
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
            connector_posts,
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
    connector_posts: Vec<Value>,
}

fn build_teams_kind(
    ctx: instrukt_company::KindBuildContext<'_>,
) -> Result<Box<dyn Kind>, ConnectorError> {
    let endpoint =
        TeamsEndpoint::from_lookup_metered(ctx.env, ctx.gate, ctx.meter, ctx.caller, ctx.mode)?;
    Ok(Box::new(TeamsKind::new(endpoint)))
}

fn deliver_group_turn(
    mode: GraphAttachmentMode,
    transcription_reply: (u16, String),
    incoming_attachments: Vec<Attachment>,
) -> Result<(CapturedTurn, usize, usize), Box<dyn Error>> {
    deliver_group_turn_with_options(
        mode,
        transcription_reply,
        incoming_attachments,
        false,
        false,
    )
}

fn deliver_group_turn_with_options(
    mode: GraphAttachmentMode,
    transcription_reply: (u16, String),
    incoming_attachments: Vec<Attachment>,
    fail_connector_send: bool,
    redeliver_after_retry_pending: bool,
) -> Result<(CapturedTurn, usize, usize), Box<dyn Error>> {
    install_declarations();
    let mock = MockMicrosoftServer::start(mode, transcription_reply, fail_connector_send)?;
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
    repo::git(&company_dir, ["init", "--quiet", "--initial-branch=main"])?;
    repo::git(&company_dir, ["add", COMPANY_DOCUMENT])?;
    repo::git(&company_dir, ["commit", "--quiet", "-m", "init"])?;
    index::write_assistance_index(&home)?;

    let candidate = Admitted::load(&home)?;
    assert!(
        candidate.complete,
        "admitted generation must be complete: {:?}",
        candidate.findings
    );
    let current = Current::new(candidate.generation);

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let fake_adapter = Arc::new(FakeRuntimeAdapter::new(FakeRuntimeConfig {
        default_state: SessionState::Running,
        accepted_start: true,
        fixed_create_session: Some("t3:sess-teams-att".into()),
        ..FakeRuntimeConfig::default()
    }));
    *fake_adapter
        .on_dispatched
        .lock()
        .map_err(|_| std::io::Error::other("lock poisoned"))? = Some(shutdown_tx);
    let adapter: Arc<dyn RuntimeAdapter> = Arc::clone(&fake_adapter) as Arc<dyn RuntimeAdapter>;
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
        sender_name: None,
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
            sender_display: None,
            written_at: now,
            text: "Please review".to_owned(),
            is_direct: false,
            thread: None,
            attachments: incoming_attachments,
            registration: Some(reg),
            reply_reference: Some(reply_ref),
            edit: None,
            channel: None,
        },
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
    let outcome = rt.block_on(handler.handle(delivery, shutdown_rx));
    assert!(
        matches!(outcome, KeyedOutcome::Ack | KeyedOutcome::Interrupted),
        "unexpected handler outcome: {outcome:?}"
    );
    drop(handler);
    drop(supervision);

    if redeliver_after_retry_pending {
        // Simulate a runner restart + redelivery while the turn is retry_pending:
        // tear down the first handler above, construct a brand-new Ports +
        // handler (fresh EphemeralTracker) against the same persisted
        // state/instrukt.db, and redeliver the exact same message.
        let state = instrukt_runner::state::RunnerState::new(&home);
        state.write::<_, instrukt_runner::state::StateError>(|tx| {
            let path = instrukt_runner::state::db_path(tx);
            tx.execute(
                "UPDATE conversation_turns SET attempt_status='retry_pending', dispatch_command_id=NULL WHERE message='msg-1'",
                [],
            )
            .map_err(instrukt_runner::state::sql(&path))?;
            Ok(())
        })?;
        let (shutdown_tx2, shutdown_rx2) = watch::channel(false);
        *fake_adapter
            .on_dispatched
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))? = Some(shutdown_tx2);
        let candidate2 = Admitted::load(&home)?;
        assert!(
            candidate2.complete,
            "reloaded admitted generation must be complete: {:?}",
            candidate2.findings
        );
        let current2 = Current::new(candidate2.generation);
        let adapter2: Arc<dyn RuntimeAdapter> =
            Arc::clone(&fake_adapter) as Arc<dyn RuntimeAdapter>;
        let runtimes2 =
            RuntimeRegistry::new().with(Arc::new(StubRuntimeFactory { adapter: adapter2 }));
        let env2 = Env::from_pairs([(API_URL_SETTING, mock.base_url.as_str())]);
        let clock2: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);
        let ports2 = Ports::new(
            vec![RegisteredKind {
                declaration: &TEAMS_DECLARATION,
                build: build_teams_kind,
            }],
            CallMeter::new(),
        );
        let (supervise_tx2, _supervise_rx2) = mpsc::channel(4);
        let mut supervision2 = ports2.start(CompanyStart {
            home: &home,
            current: &current2,
            env: &env2,
            clock: Arc::clone(&clock2),
            publisher: Arc::new(NoopPublisher),
            supervise: supervise_tx2,
        })?;
        supervision2.check();
        let handler2 = ports2.conversation_handler(ConversationConsumerContext {
            home: home.clone(),
            current: current2,
            env: env2,
            runtimes: runtimes2,
            clock: clock2,
            session_attribution: None,
        })?;
        let redeliver = KeyedDelivery {
            payload: serde_json::to_vec(&wire)?,
            sequence: 2,
            delivered: 2,
            published: now,
        };
        let outcome2 = rt.block_on(handler2.handle(redeliver, shutdown_rx2));
        assert!(
            matches!(outcome2, KeyedOutcome::Ack | KeyedOutcome::Interrupted),
            "unexpected redelivery outcome: {outcome2:?}"
        );
        drop(handler2);
        drop(supervision2);
    }

    let denied_hits = mock.denied_content_hits.load(Ordering::SeqCst);
    let denied_perm_hits = mock.denied_permissions_hits.load(Ordering::SeqCst);
    let connector_posts = mock
        .connector_posts
        .lock()
        .map_err(|_| std::io::Error::other("lock poisoned"))?
        .clone();
    let mut turns = fake_adapter
        .captured
        .lock()
        .map_err(|_| std::io::Error::other("lock poisoned"))?;
    if redeliver_after_retry_pending {
        assert_eq!(
            turns.len(),
            2,
            "both initial delivery and restarted redelivery must reach runtime dispatch"
        );
    }
    let (prompt, files) = turns.pop().ok_or("expected runtime turn creation")?;
    let turn = CapturedTurn {
        prompt,
        files,
        connector_posts,
    };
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
    // Platform echoes the verbatim transcript card before runtime dispatch starts.
    assert_eq!(turn.connector_posts.len(), 1);
    let card_body = turn.connector_posts[0]["attachments"][0]["content"]["body"]
        .as_array()
        .ok_or("missing Teams echo card body")?;
    assert_eq!(card_body[0]["id"], "instrukt:voice-transcript:v1");
    assert_eq!(card_body[0]["inlines"][0]["text"], "Ada Lovelace");
    assert_eq!(card_body[0]["inlines"][0]["weight"], "bolder");
    assert_eq!(card_body[0]["inlines"][1]["text"], " said:");
    assert_eq!(card_body[0]["inlines"][1]["weight"], "default");
    assert_eq!(
        card_body[1]["items"][0]["inlines"][1]["text"],
        "Approve the Q4 budget"
    );
    insta::assert_snapshot!(
        "teams-transcribed-voice-prompt",
        normalize_prompt(&turn.prompt)
    );
    Ok(())
}

#[test]
fn teams_voice_transcript_echo_continues_on_post_failure_and_suppresses_redelivery() -> TestResult {
    let voice = vec![Attachment {
        id: "voice-1".to_owned(),
        name: "voice-note.ogg".to_owned(),
        media_type: "audio/ogg".to_owned(),
        size: None,
        locator: Some("teams-media:voice-1".to_owned()),
    }];

    // Failed echo post does not hold the turn.
    let (failed_turn, _, _) = deliver_group_turn_with_options(
        GraphAttachmentMode::Voice,
        (200, json!({"text": "Run the report"}).to_string()),
        voice.clone(),
        true,
        false,
    )?;
    assert_eq!(failed_turn.connector_posts.len(), 1);
    assert!(failed_turn.prompt.contains("Run the report"));

    // Redelivery after retry_pending does not repost the transcript.
    let (redelivered_turn, _, _) = deliver_group_turn_with_options(
        GraphAttachmentMode::Voice,
        (200, json!({"text": "Only echo once"}).to_string()),
        voice,
        false,
        true,
    )?;
    assert_eq!(redelivered_turn.connector_posts.len(), 1);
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
    assert!(
        turn.connector_posts.is_empty(),
        "untranscribable voice clip must not post a transcript echo"
    );
    insta::assert_snapshot!(
        "teams-degraded-voice-prompt",
        normalize_prompt(&turn.prompt)
    );
    Ok(())
}
