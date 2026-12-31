//! Integration tests for conversation ingress, sign-in returns and
//! cross-computer XKey relay over ephemeral real `nats-server`.

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use instrukt_connector::{Declaration, Field, IdentifierFormat, Rule, Transport};
use instrukt_core::config::{
    ConversationRoute, ConversationRouteDelivery, ConversationRouteIdentity, GLOBAL_SCHEMA_VERSION,
    NatsClusterEndpoint, NatsSettings, RoutePairing, install_connector_declarations,
};
use instrukt_core::digest::sha256_hex;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::MachineId;
use instrukt_outside::{CallKey, CallMeter};
use instrukt_runner::interfaces::{
    AcceptedConversationSubmission, ConversationHttpRequest, ConversationIngressRequest,
    ConversationIntake, ConversationIntakeError, ConversationVerifyOutcome,
};
use instrukt_runner::transport::conversation_relay::{
    DestinationRelayRoute, IngressRelayKeys, LocalAcceptFn, RelayAckStatus, RelayError,
    publish_local_conversation_within, relay_reply_prefix, relay_reply_subject,
    relay_submit_subject, send_remote_submission, serve_destination_route,
};
use instrukt_runner::transport::{
    CONVERSATIONS_STREAM, CONVERSATIONS_SUBJECT, EventScope, NatsClient, NatsEndpoints,
};
use instrukt_runner::webhooks::{ServeRequest, serve_prepared};
use jiff::{SignedDuration, Timestamp};
use nkeys::{KeyPair, XKey};
use tokio::sync::{Notify, oneshot, watch};
use tracing::field::Visit;

const TEST_PUSH_FIELDS: &[Field] = &[
    Field {
        name: "tenant_id",
        rule: Rule::Identifier {
            required: true,
            default: None,
            format: IdentifierFormat::Plain,
            meaning: "tenant id",
        },
    },
    Field {
        name: "app_id",
        rule: Rule::Identifier {
            required: true,
            default: None,
            format: IdentifierFormat::Plain,
            meaning: "app id",
        },
    },
];
const TEST_PUSH_REG_FIELDS: &[&str] = &["tenant_id", "app_id"];
static TEST_PUSH_DECL: Declaration = Declaration {
    key: "teams_intake_test",
    transport: Transport::Push {
        registration_fields: TEST_PUSH_REG_FIELDS,
        supports_handshake: false,
        verification_secrets: &[],
    },
    message_chars: 3_500,
    setup: "test push connector",
    manifest: None,
    fields: TEST_PUSH_FIELDS,
};

const TEST_HANDSHAKE_FIELDS: &[Field] = &[Field {
    name: "phone_number_id",
    rule: Rule::Identifier {
        required: true,
        default: None,
        format: IdentifierFormat::Plain,
        meaning: "phone number id",
    },
}];
const TEST_HANDSHAKE_REG_FIELDS: &[&str] = &["phone_number_id"];
static TEST_HANDSHAKE_DECL: Declaration = Declaration {
    key: "whatsapp_intake_test",
    transport: Transport::Push {
        registration_fields: TEST_HANDSHAKE_REG_FIELDS,
        supports_handshake: true,
        verification_secrets: &["app_secret", "verify_token"],
    },
    message_chars: 4_096,
    setup: "test handshake push connector",
    manifest: None,
    fields: TEST_HANDSHAKE_FIELDS,
};

static TEST_DECLS: [&Declaration; 2] = [&TEST_PUSH_DECL, &TEST_HANDSHAKE_DECL];

fn install_push_declaration() {
    install_connector_declarations(&TEST_DECLS);
}

fn find_nats_server() -> Result<PathBuf, Box<dyn std::error::Error>> {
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

fn free_loopback_port() -> Result<u16, Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

fn start_nats_with_conf(conf_body: &str) -> Result<DisposableNats, Box<dyn std::error::Error>> {
    let bin = find_nats_server()?;
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-relay-nats-"))?;
    let js_dir = dir.path().join("js");
    fsx::create_dir_all(&js_dir)?;
    let port = free_loopback_port()?;
    let conf_path = dir.path().join("nats.conf");
    let escaped_js = js_dir
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let full_conf = format!(
        "host: \"127.0.0.1\"\nport: {port}\njetstream {{\n  store_dir: \"{escaped_js}\"\n}}\n{conf_body}\n"
    );
    fsx::write(&conf_path, full_conf)?;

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
        if let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            use std::io::Read as _;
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
    let _ = child.kill();
    Err("timed out waiting for disposable nats-server".into())
}

struct RemoteRouteSpec<'a> {
    token: &'a str,
    ingress_comp: &'a str,
    dest_comp: &'a str,
    company: &'a str,
    connector: &'a str,
    app_id: &'a str,
    in_pub: &'a str,
    dst_pub: &'a str,
}

fn make_remote_route(
    spec: RemoteRouteSpec<'_>,
) -> Result<ConversationRoute, Box<dyn std::error::Error>> {
    let mut registration = BTreeMap::new();
    registration.insert("tenant_id".to_owned(), "tenant-1".to_owned());
    registration.insert("app_id".to_owned(), spec.app_id.to_owned());
    Ok(ConversationRoute {
        route: spec.token.to_owned(),
        kind: "teams_intake_test".to_owned(),
        ingress_computer: MachineId::parse(spec.ingress_comp).ok_or("bad ingress id")?,
        delivery: ConversationRouteDelivery::Remote {
            computer: MachineId::parse(spec.dest_comp).ok_or("bad dest id")?,
            pairing: RoutePairing {
                ingress_public_key: spec.in_pub.to_owned(),
                destination_public_key: spec.dst_pub.to_owned(),
                ingress_private_key: "${IN_PRIV}".to_owned(),
                destination_private_key: "${DST_PRIV}".to_owned(),
            },
        },
        company: ProjectSlug::parse(spec.company)?,
        connector: ProjectSlug::parse(spec.connector)?,
        registration,
    })
}

fn ensure_conversations_stream(client: &NatsClient) -> Result<(), Box<dyn std::error::Error>> {
    client.ensure_stream(async_nats::jetstream::stream::Config {
        name: CONVERSATIONS_STREAM.to_owned(),
        subjects: vec![CONVERSATIONS_SUBJECT.to_owned()],
        duplicate_window: Duration::from_secs(3600),
        ..Default::default()
    })?;
    client.ensure_stream(async_nats::jetstream::stream::Config {
        name: EventScope::Local.stream().to_owned(),
        subjects: vec![EventScope::Local.subject().to_owned()],
        duplicate_window: Duration::from_secs(3600),
        ..Default::default()
    })?;
    Ok(())
}

struct BarrierGate {
    started: Notify,
    release: Notify,
}

impl BarrierGate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: Notify::new(),
            release: Notify::new(),
        })
    }
}

struct TestIntake {
    slow_gate: Option<Arc<BarrierGate>>,
    meter: CallMeter,
    now: Timestamp,
    accepted_count: AtomicUsize,
}

#[async_trait::async_trait]
impl ConversationIntake for TestIntake {
    fn kind_supports_handshake(&self, kind: &str) -> bool {
        kind == "whatsapp_intake_test"
    }

    async fn verify_http(
        &self,
        request: ConversationIngressRequest<'_>,
    ) -> Result<ConversationVerifyOutcome, ConversationIntakeError> {
        self.meter.record_call(
            &CallKey::new("microsoft", "acme", "ingress.teams"),
            "bot.jwks",
            true,
            self.now,
        );
        let (headers, body) = match request.http {
            ConversationHttpRequest::Delivery { headers, body } => (headers, body),
            ConversationHttpRequest::Handshake { query } => {
                if request.route.kind != "whatsapp_intake_test" {
                    return Err(ConversationIntakeError::Malformed("no handshake".into()));
                }
                let mut mode = None;
                let mut token = None;
                let mut challenge = None;
                for (k, v) in form_urlencoded::parse(query.as_bytes()) {
                    match k.as_ref() {
                        "hub.mode" => mode = Some(v.into_owned()),
                        "hub.verify_token" => token = Some(v.into_owned()),
                        "hub.challenge" => challenge = Some(v.into_owned()),
                        _ => {
                            return Err(ConversationIntakeError::Malformed(
                                "unexpected param".into(),
                            ));
                        }
                    }
                }
                if mode.as_deref() != Some("subscribe") {
                    return Err(ConversationIntakeError::Malformed("bad mode".into()));
                }
                if token.as_deref() != Some("good-verify-token") {
                    return Err(ConversationIntakeError::Unauthorized(
                        "verify token mismatch".into(),
                    ));
                }
                let ch = challenge.ok_or_else(|| {
                    ConversationIntakeError::Malformed("missing challenge".into())
                })?;
                return Ok(ConversationVerifyOutcome::Challenge(ch));
            }
        };
        let mut authorization: Option<&str> = None;
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("authorization") {
                if authorization.is_some() {
                    return Err(ConversationIntakeError::Unauthorized(
                        "duplicate Authorization header".into(),
                    ));
                }
                authorization = Some(value.as_str());
            }
        }
        if authorization != Some("Bearer valid-token") {
            return Err(ConversationIntakeError::Unauthorized(
                "missing or invalid bearer token".into(),
            ));
        }
        let val: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ConversationIntakeError::Malformed("invalid json".into()))?;
        if val.get("slow").and_then(|v| v.as_bool()) == Some(true)
            && let Some(gate) = &self.slow_gate
        {
            gate.started.notify_one();
            gate.release.notified().await;
        }
        if val.get("type").and_then(|v| v.as_str()) == Some("conversationUpdate") {
            return Ok(ConversationVerifyOutcome::Ignored);
        }
        if let Some(batch) = val.get("batch").and_then(|v| v.as_array()) {
            let mut out = Vec::with_capacity(batch.len());
            for item in batch {
                let id = item
                    .as_str()
                    .ok_or_else(|| ConversationIntakeError::Malformed("bad batch item".into()))?;
                out.push(AcceptedConversationSubmission {
                    msg_id: format!("conv:{id}"),
                    payload: serde_json::to_vec(&serde_json::json!({ "id": id }))
                        .map_err(|_| ConversationIntakeError::Malformed("encode".into()))?,
                });
            }
            return Ok(ConversationVerifyOutcome::Messages(out));
        }
        let id = val
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ConversationIntakeError::Malformed("missing activity id".into()))?;
        Ok(ConversationVerifyOutcome::Messages(vec![
            AcceptedConversationSubmission {
                msg_id: format!("conv:{id}"),
                payload: body.to_vec(),
            },
        ]))
    }

    fn validate_local_acceptance(
        &self,
        _home: &Home,
        _admitted: Option<&instrukt_core::config::Admitted>,
        _target: &ConversationRouteIdentity,
        _msg_id: &str,
        _payload: &[u8],
    ) -> Result<(), ConversationIntakeError> {
        self.accepted_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn write_local_ingress_home(
    home: &Home,
    computer: &str,
    http_port: u16,
    nats_url: &str,
    nats_seed: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    fsx::create_dir_all(home.root())?;
    fsx::write(
        home.global_config(),
        format!(
            concat!(
                "schema_version: {g}\n",
                "nats:\n",
                "  local:\n",
                "    url: '{nats_url}'\n",
                "  seed: '${{NATS_SEED}}'\n",
                "ingress:\n",
                "  computer: '{comp}'\n",
                "  url: 'https://ingress.example.test'\n",
                "  port: {http_port}\n",
                "  conversations:\n",
                "    route-alpha:\n",
                "      kind: teams_intake_test\n",
                "      company: acme\n",
                "      connector: teams\n",
                "      computer: '{comp}'\n",
                "      registration:\n",
                "        tenant_id: tenant-1\n",
                "        app_id: app-1\n",
                "    route-wa:\n",
                "      kind: whatsapp_intake_test\n",
                "      company: acme\n",
                "      connector: whatsapp\n",
                "      computer: '{comp}'\n",
                "      registration:\n",
                "        phone_number_id: '15550001111'\n",
            ),
            g = GLOBAL_SCHEMA_VERSION,
            comp = computer,
            nats_url = nats_url,
            http_port = http_port,
        ),
    )?;
    let secrets_path = home.root().join("secrets.env");
    fsx::write(&secrets_path, format!("NATS_SEED={nats_seed}\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fsx::set_permissions(&secrets_path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

struct LocalIngressHarness {
    _nats: DisposableNats,
    _dir: tempfile::TempDir,
    home: Home,
    client: NatsClient,
    base_url: String,
    http: reqwest::Client,
    stop_tx: watch::Sender<bool>,
    server_thread:
        Option<std::thread::JoinHandle<Result<(), instrukt_runner::webhooks::WebhookError>>>,
}

impl LocalIngressHarness {
    fn start(slow_gate: Option<Arc<BarrierGate>>) -> Result<Self, Box<dyn std::error::Error>> {
        install_push_declaration();
        let nats_kp = KeyPair::new_user();
        let nats_pub = nats_kp.public_key();
        let nats_seed = nats_kp.seed()?;
        let nats = start_nats_with_conf(&format!(
            "authorization {{\n  users: [\n    {{ nkey: \"{nats_pub}\" }}\n  ]\n}}"
        ))?;
        let client = NatsClient::connect_local(&NatsSettings {
            local: nats.url.clone(),
            cluster: None,
            seed: nats_seed.clone(),
        })?;
        ensure_conversations_stream(&client)?;

        let dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-http-intake-"))?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let comp = instrukt_core::machine::machine_id(&home)?;
        let http_port = free_loopback_port()?;
        write_local_ingress_home(&home, comp.as_str(), http_port, &nats.url, &nats_seed)?;

        let now: Timestamp = "2026-12-10T12:00:00Z".parse()?;
        let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);
        let meter = CallMeter::new();
        let intake = Arc::new(TestIntake {
            slow_gate,
            meter: meter.clone(),
            now,
            accepted_count: AtomicUsize::new(0),
        });

        let (stop_tx, stop_rx) = watch::channel(false);
        let srv_home = home.clone();
        let srv_clock = Arc::clone(&clock);
        let srv_intake: Arc<dyn ConversationIntake> = Arc::clone(&intake) as _;
        let srv_meter = meter.clone();
        // The receiver logs where the test that starts it does.
        let log = tracing::dispatcher::get_default(tracing::Dispatch::clone);
        let server_thread = std::thread::spawn(move || {
            tracing::dispatcher::with_default(&log, || {
                serve_prepared(ServeRequest {
                    home: &srv_home,
                    clock: srv_clock,
                    socket_activation: false,
                    prepared: None,
                    conversation_intake: srv_intake,
                    meter: srv_meter,
                    shutdown: Some(stop_rx),
                })
            })
        });

        let wait_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < wait_deadline {
            if server_thread.is_finished() {
                let res = server_thread
                    .join()
                    .map_err(|_| std::io::Error::other("server thread panicked"))?;
                return Err(format!("serve_prepared exited early: {res:?}").into());
            }
            if std::net::TcpStream::connect(("127.0.0.1", http_port)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()?;
        Ok(Self {
            _nats: nats,
            _dir: dir,
            home,
            client,
            base_url: format!("http://127.0.0.1:{http_port}"),
            http,
            stop_tx,
            server_thread: Some(server_thread),
        })
    }

    fn stop(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.stop_tx.send_replace(true);
        if let Some(handle) = self.server_thread.take() {
            let join_res = handle
                .join()
                .map_err(|_| std::io::Error::other("server thread panicked"))?;
            join_res?;
        }
        Ok(())
    }
}

impl Drop for LocalIngressHarness {
    fn drop(&mut self) {
        self.stop_tx.send_replace(true);
        if let Some(handle) = self.server_thread.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn local_http_intake_publishes_addressed_message_only_to_conversations_and_hands_over_meter()
-> Result<(), Box<dyn std::error::Error>> {
    let mut harness = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let resp = harness
            .http
            .post(format!(
                "{}/hooks/inbound/conversations/route-alpha",
                harness.base_url
            ))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"id":"msg-1","type":"message"}"#)
            .send()
            .await?;
        assert_eq!(resp.status().as_u16(), 200);
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;

    let conv_info = harness
        .client
        .stream_info(CONVERSATIONS_STREAM)?
        .ok_or("missing conversations stream")?;
    assert_eq!(conv_info.state.messages, 1);
    let event_info = harness
        .client
        .stream_info(EventScope::Local.stream())?
        .ok_or("missing local events stream")?;
    assert_eq!(
        event_info.state.messages, 0,
        "conversation intake must never publish to event subscribers"
    );

    // Shutdown drains in-flight tasks including post-reply outside-call meter handover.
    harness.stop()?;
    let read = instrukt_core::state_db::StateRead::open(&harness.home)?
        .ok_or("state database missing after meter handover")?;
    let count: i64 = read.conn().query_row(
        "SELECT COALESCE(SUM(count), 0) FROM outside_call_counts WHERE caller = 'ingress.teams'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        count, 1,
        "receiver verification counts must be handed over to outside_calls after responding"
    );
    Ok(())
}

#[test]
fn local_http_intake_keeps_signin_responsive_while_verifier_blocks()
-> Result<(), Box<dyn std::error::Error>> {
    let gate = BarrierGate::new();
    let mut harness = LocalIngressHarness::start(Some(Arc::clone(&gate)))?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let slow_http = harness.http.clone();
        let slow_url = format!(
            "{}/hooks/inbound/conversations/route-alpha",
            harness.base_url
        );
        let slow_task = tokio::spawn(async move {
            slow_http
                .post(&slow_url)
                .header("Authorization", "Bearer valid-token")
                .header("Content-Type", "application/json")
                .body(r#"{"id":"slow-1","type":"message","slow":true}"#)
                .send()
                .await
        });

        // Wait deterministically until the slow verifier is actively running.
        gate.started.notified().await;

        let signin_resp = harness
            .http
            .get(format!(
                "{}/hooks/inbound/sign-in/0123456789abcdef0123456789abcdef",
                harness.base_url
            ))
            .send()
            .await?;
        assert_eq!(signin_resp.status().as_u16(), 200);
        assert!(
            !slow_task.is_finished(),
            "sign-in return completed while slow conversation verification was still blocked"
        );

        gate.release.notify_one();
        let slow_resp = slow_task.await??;
        assert_eq!(slow_resp.status().as_u16(), 200);
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    harness.stop()?;
    Ok(())
}

#[test]
fn local_http_intake_drains_inflight_request_on_shutdown() -> Result<(), Box<dyn std::error::Error>>
{
    let gate = BarrierGate::new();
    let mut harness = LocalIngressHarness::start(Some(Arc::clone(&gate)))?;
    let rt = instrukt_outside::runtime::runtime()?;
    let slow_http = harness.http.clone();
    let slow_url = format!(
        "{}/hooks/inbound/conversations/route-alpha",
        harness.base_url
    );
    let slow_task = rt.spawn(async move {
        slow_http
            .post(&slow_url)
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"id":"drain-1","type":"message","slow":true}"#)
            .send()
            .await
    });

    rt.block_on(gate.started.notified());
    harness.stop()?;

    let slow_resp = rt.block_on(slow_task)??;
    assert_eq!(slow_resp.status().as_u16(), 503);
    Ok(())
}

#[test]
fn local_http_intake_acknowledges_ignored_activity_without_publishing()
-> Result<(), Box<dyn std::error::Error>> {
    let mut harness = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let resp = harness
            .http
            .post(format!(
                "{}/hooks/inbound/conversations/route-alpha",
                harness.base_url
            ))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"id":"ign-1","type":"conversationUpdate"}"#)
            .send()
            .await?;
        assert_eq!(resp.status().as_u16(), 200);
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    let conv_info = harness
        .client
        .stream_info(CONVERSATIONS_STREAM)?
        .ok_or("missing conversations stream")?;
    assert_eq!(conv_info.state.messages, 0);
    harness.stop()?;
    Ok(())
}

#[test]
fn local_http_intake_rejects_missing_authorization_with_401()
-> Result<(), Box<dyn std::error::Error>> {
    let mut harness = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let base = &harness.base_url;
        let unauth = harness
            .http
            .post(format!("{base}/hooks/inbound/conversations/route-alpha"))
            .header("Content-Type", "application/json")
            .body(r#"{"id":"u-1"}"#)
            .send()
            .await?;
        assert_eq!(unauth.status().as_u16(), 401);
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    harness.stop()?;
    Ok(())
}

#[test]
fn local_http_intake_rejects_unknown_route_with_404() -> Result<(), Box<dyn std::error::Error>> {
    let mut harness = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let base = &harness.base_url;
        let unknown = harness
            .http
            .post(format!("{base}/hooks/inbound/conversations/unknown-route"))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"id":"u-2"}"#)
            .send()
            .await?;
        assert_eq!(unknown.status().as_u16(), 404);
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    harness.stop()?;
    Ok(())
}

#[test]
fn local_http_intake_rejects_query_string_with_404() -> Result<(), Box<dyn std::error::Error>> {
    let mut harness = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let base = &harness.base_url;
        let with_query = harness
            .http
            .post(format!(
                "{base}/hooks/inbound/conversations/route-alpha?x=1"
            ))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"id":"u-3"}"#)
            .send()
            .await?;
        assert_eq!(with_query.status().as_u16(), 404);
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    harness.stop()?;
    Ok(())
}

#[test]
fn local_http_intake_rejects_non_post_method_with_405() -> Result<(), Box<dyn std::error::Error>> {
    let mut harness = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let base = &harness.base_url;
        let wrong_method = harness
            .http
            .get(format!("{base}/hooks/inbound/conversations/route-alpha"))
            .send()
            .await?;
        assert_eq!(wrong_method.status().as_u16(), 405);
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    harness.stop()?;
    Ok(())
}

#[test]
fn local_http_intake_rejects_non_json_content_type_with_415()
-> Result<(), Box<dyn std::error::Error>> {
    let mut harness = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let base = &harness.base_url;
        let wrong_ct = harness
            .http
            .post(format!("{base}/hooks/inbound/conversations/route-alpha"))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "text/plain")
            .body("hi")
            .send()
            .await?;
        assert_eq!(wrong_ct.status().as_u16(), 415);
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    harness.stop()?;
    Ok(())
}

struct RemoteRelayHarness {
    _cluster_nats: DisposableNats,
    _dest_local_nats: DisposableNats,
    ingress_comp: &'static str,
    dest_comp: &'static str,
    route_a: ConversationRoute,
    route_b: ConversationRoute,
    submit_a: String,
    ingress_client: NatsClient,
    dest_cluster_client: NatsClient,
    rogue_client: NatsClient,
    admin_client: NatsClient,
    dest_local_client: NatsClient,
    in_x_a: XKey,
    dst_x_a: XKey,
    in_x_b: XKey,
    dst_x_b: XKey,
    rogue_x: XKey,
    now: Timestamp,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl RemoteRelayHarness {
    // The route's ready signal follows a client-side flush. Before sending from
    // another connection, observe a later operation on the destination socket
    // at the broker. Use an unused reply subject so no probe enters the stream.
    async fn confirm_route_subscriptions(&self) -> Result<(), Box<dyn std::error::Error>> {
        let subject = relay_reply_subject(self.ingress_comp, "route-alpha", "fixture-ready");
        let admin = self.admin_client.core_client();
        let mut probe = admin.subscribe(subject.clone()).await?;
        // First confirm the observer's own subscription on its connection.
        // The destination marker then confirms all preceding route subscriptions.
        for (client, marker) in [
            (admin, "observer"),
            (self.dest_cluster_client.core_client(), "destination"),
        ] {
            client.publish(subject.clone(), marker.into()).await?;
            client.flush().await?;
            let received = tokio::time::timeout(Duration::from_secs(3), probe.next())
                .await
                .map_err(|_| "timed out confirming relay subscription readiness")?
                .ok_or("relay readiness subscription closed")?;
            assert_eq!(received.payload.as_ref(), marker.as_bytes());
        }
        Ok(())
    }

    fn start() -> Result<Self, Box<dyn std::error::Error>> {
        install_push_declaration();
        let ingress_comp = "1111111111111111";
        let dest_comp = "2222222222222222";

        let in_x_a = XKey::new();
        let dst_x_a = XKey::new();
        let in_x_b = XKey::new();
        let dst_x_b = XKey::new();
        let rogue_x = XKey::new();

        let route_a = make_remote_route(RemoteRouteSpec {
            token: "route-alpha",
            ingress_comp,
            dest_comp,
            company: "acme",
            connector: "teams",
            app_id: "app-a",
            in_pub: &in_x_a.public_key(),
            dst_pub: &dst_x_a.public_key(),
        })?;
        let route_b = make_remote_route(RemoteRouteSpec {
            token: "route-beta",
            ingress_comp,
            dest_comp,
            company: "beta",
            connector: "teams",
            app_id: "app-b",
            in_pub: &in_x_b.public_key(),
            dst_pub: &dst_x_b.public_key(),
        })?;

        let ingress_nkey = KeyPair::new_user();
        let dest_nkey = KeyPair::new_user();
        let rogue_nkey = KeyPair::new_user();
        let admin_nkey = KeyPair::new_user();

        let submit_a = relay_submit_subject(dest_comp, "route-alpha");
        let submit_b = relay_submit_subject(dest_comp, "route-beta");
        let reply_a_wild = format!("{}.*", relay_reply_prefix(ingress_comp, "route-alpha"));
        let reply_b_wild = format!("{}.*", relay_reply_prefix(ingress_comp, "route-beta"));

        let cluster_nats = start_nats_with_conf(&format!(
            r#"authorization {{
  users: [
    {{
      nkey: "{ingress_pub}"
      permissions: {{
        publish: ["{submit_a}", "{submit_b}"]
        subscribe: ["{reply_a_wild}", "{reply_b_wild}"]
      }}
    }}
    {{
      nkey: "{dest_pub}"
      permissions: {{
        subscribe: ["{submit_a}", "{submit_b}"]
        publish: ["{reply_a_wild}", "{reply_b_wild}"]
      }}
    }}
    {{
      nkey: "{rogue_pub}"
      permissions: {{
        publish: ["{submit_a}", "{reply_a_wild}"]
        subscribe: ["{submit_a}", "{reply_a_wild}"]
      }}
    }}
    {{
      nkey: "{admin_pub}"
    }}
  ]
}}"#,
            ingress_pub = ingress_nkey.public_key(),
            dest_pub = dest_nkey.public_key(),
            rogue_pub = rogue_nkey.public_key(),
            admin_pub = admin_nkey.public_key(),
        ))?;
        let dest_local_nats = start_nats_with_conf("")?;

        let ingress_client = NatsClient::connect_local(&NatsSettings {
            local: cluster_nats.url.clone(),
            cluster: None,
            seed: ingress_nkey.seed()?,
        })?;
        let dest_cluster_client = NatsClient::connect_local(&NatsSettings {
            local: cluster_nats.url.clone(),
            cluster: None,
            seed: dest_nkey.seed()?,
        })?;
        let rogue_client = NatsClient::connect_local(&NatsSettings {
            local: cluster_nats.url.clone(),
            cluster: None,
            seed: rogue_nkey.seed()?,
        })?;
        let admin_client = NatsClient::connect_local(&NatsSettings {
            local: cluster_nats.url.clone(),
            cluster: None,
            seed: admin_nkey.seed()?,
        })?;
        let dest_local_client = NatsClient::connect_local(&NatsSettings {
            local: dest_local_nats.url.clone(),
            cluster: None,
            seed: dest_nkey.seed()?,
        })?;
        ensure_conversations_stream(&dest_local_client)?;

        let now: Timestamp = "2026-12-10T12:00:00Z".parse()?;
        let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);

        Ok(Self {
            _cluster_nats: cluster_nats,
            _dest_local_nats: dest_local_nats,
            ingress_comp,
            dest_comp,
            route_a,
            route_b,
            submit_a,
            ingress_client,
            dest_cluster_client,
            rogue_client,
            admin_client,
            dest_local_client,
            in_x_a,
            dst_x_a,
            in_x_b,
            dst_x_b,
            rogue_x,
            now,
            clock,
        })
    }
}

fn make_accept(
    counter: Arc<AtomicUsize>,
    local: NatsClient,
    delay_once: Option<(Arc<AtomicBool>, Arc<BarrierGate>)>,
) -> LocalAcceptFn {
    Arc::new(move |_target, submission, deadline| {
        let counter = Arc::clone(&counter);
        let local = local.clone();
        let delay_once = delay_once.clone();
        Box::pin(async move {
            match publish_local_conversation_within(
                &local,
                &submission.msg_id,
                submission.payload,
                deadline,
            )
            .await
            {
                Ok(_) => {
                    counter.fetch_add(1, Ordering::SeqCst);
                    if let Some((flag, gate)) = delay_once
                        && flag.swap(false, Ordering::SeqCst)
                    {
                        gate.started.notify_one();
                        gate.release.notified().await;
                    }
                    RelayAckStatus::Accepted
                }
                Err(err) => RelayAckStatus::Unavailable {
                    reason: err.to_string(),
                },
            }
        })
    })
}

#[test]
fn remote_relay_refuses_missing_cluster_and_plaintext_cluster_transport()
-> Result<(), Box<dyn std::error::Error>> {
    let key = KeyPair::new_user();
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let missing_cluster = NatsEndpoints::new(NatsSettings {
            local: "nats://127.0.0.1:4222".to_owned(),
            cluster: None,
            seed: key.seed()?,
        });
        assert!(
            missing_cluster
                .cluster_tls_endpoint_within(Duration::from_secs(1))
                .await
                .is_err(),
            "missing cluster must refuse local fallback"
        );
        let plain_cluster = NatsEndpoints::new(NatsSettings {
            local: "nats://127.0.0.1:4222".to_owned(),
            cluster: Some(
                NatsClusterEndpoint::parse("nats://127.0.0.1:4223").ok_or("bad cluster url")?,
            ),
            seed: key.seed()?,
        });
        assert!(
            plain_cluster
                .cluster_tls_endpoint_within(Duration::from_secs(1))
                .await
                .is_err(),
            "plaintext nats:// cluster must be refused for remote conversation relay"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

#[test]
fn remote_relay_returns_unavailable_when_destination_responder_is_absent()
-> Result<(), Box<dyn std::error::Error>> {
    let h = RemoteRelayHarness::start()?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let res = send_remote_submission(
            &h.ingress_client,
            &h.route_a,
            IngressRelayKeys {
                ingress_private_seed: &h.in_x_a.seed()?,
                ingress_public_key: &h.in_x_a.public_key(),
                destination_public_key: &h.dst_x_a.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:absent-1".to_owned(),
                payload: br#"{"id":"absent-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_millis(200),
            h.clock.as_ref(),
        )
        .await;
        assert!(matches!(res, Err(RelayError::Unavailable(_))));
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

#[test]
fn remote_relay_isolates_competing_routes_and_never_leaks_to_event_subscribers()
-> Result<(), Box<dyn std::error::Error>> {
    let h = RemoteRelayHarness::start()?;
    let (stop_tx, stop_rx) = watch::channel(false);
    let accepted_a = Arc::new(AtomicUsize::new(0));
    let accepted_b = Arc::new(AtomicUsize::new(0));

    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let mut cluster_event_sub = h
            .admin_client
            .core_client()
            .subscribe(EventScope::Cluster.subject().to_owned())
            .await?;
        h.admin_client.core_client().flush().await?;

        let (ready_a_tx, ready_a_rx) = oneshot::channel();
        let task_a = tokio::spawn(serve_destination_route(
            h.dest_cluster_client.clone(),
            DestinationRelayRoute {
                target: h.route_a.identity(),
                destination_private_seed: h.dst_x_a.seed()?,
                destination_public_key: h.dst_x_a.public_key(),
                ingress_public_key: h.in_x_a.public_key(),
            },
            make_accept(Arc::clone(&accepted_a), h.dest_local_client.clone(), None),
            Arc::clone(&h.clock),
            stop_rx.clone(),
            Some(ready_a_tx),
        ));
        let (ready_b_tx, ready_b_rx) = oneshot::channel();
        let task_b = tokio::spawn(serve_destination_route(
            h.dest_cluster_client.clone(),
            DestinationRelayRoute {
                target: h.route_b.identity(),
                destination_private_seed: h.dst_x_b.seed()?,
                destination_public_key: h.dst_x_b.public_key(),
                ingress_public_key: h.in_x_b.public_key(),
            },
            make_accept(Arc::clone(&accepted_b), h.dest_local_client.clone(), None),
            Arc::clone(&h.clock),
            stop_rx.clone(),
            Some(ready_b_tx),
        ));
        ready_a_rx.await?;
        ready_b_rx.await?;
        h.confirm_route_subscriptions().await?;

        send_remote_submission(
            &h.ingress_client,
            &h.route_a,
            IngressRelayKeys {
                ingress_private_seed: &h.in_x_a.seed()?,
                ingress_public_key: &h.in_x_a.public_key(),
                destination_public_key: &h.dst_x_a.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:a-1".to_owned(),
                payload: br#"{"id":"a-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_secs(3),
            h.clock.as_ref(),
        )
        .await?;
        send_remote_submission(
            &h.ingress_client,
            &h.route_b,
            IngressRelayKeys {
                ingress_private_seed: &h.in_x_b.seed()?,
                ingress_public_key: &h.in_x_b.public_key(),
                destination_public_key: &h.dst_x_b.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:b-1".to_owned(),
                payload: br#"{"id":"b-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_secs(3),
            h.clock.as_ref(),
        )
        .await?;

        assert_eq!(accepted_a.load(Ordering::SeqCst), 1);
        assert_eq!(accepted_b.load(Ordering::SeqCst), 1);

        // Flush admin client and assert zero event publications on the cluster event subject.
        h.admin_client.core_client().flush().await?;
        let maybe_event =
            tokio::time::timeout(Duration::from_millis(50), cluster_event_sub.next()).await;
        assert!(
            maybe_event.is_err(),
            "remote conversation relay must never reach event subscribers"
        );

        stop_tx.send_replace(true);
        let _ = task_a.await;
        let _ = task_b.await;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

#[test]
fn remote_relay_ignores_unauthorized_peer_and_expired_submissions()
-> Result<(), Box<dyn std::error::Error>> {
    let h = RemoteRelayHarness::start()?;
    let (stop_tx, stop_rx) = watch::channel(false);
    let accepted_a = Arc::new(AtomicUsize::new(0));

    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let (ready_a_tx, ready_a_rx) = oneshot::channel();
        let task_a = tokio::spawn(serve_destination_route(
            h.dest_cluster_client.clone(),
            DestinationRelayRoute {
                target: h.route_a.identity(),
                destination_private_seed: h.dst_x_a.seed()?,
                destination_public_key: h.dst_x_a.public_key(),
                ingress_public_key: h.in_x_a.public_key(),
            },
            make_accept(Arc::clone(&accepted_a), h.dest_local_client.clone(), None),
            Arc::clone(&h.clock),
            stop_rx.clone(),
            Some(ready_a_tx),
        ));
        ready_a_rx.await?;
        h.confirm_route_subscriptions().await?;

        // 1. Unauthorized peer sealing with rogue XKey.
        let rogue_reply = relay_reply_subject(
            h.ingress_comp,
            "route-alpha",
            "0123456789abcdef0123456789abcdef",
        );
        let forged_plain = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "direction": "ingress_to_destination",
            "route": "route-alpha",
            "ingress_computer": h.ingress_comp,
            "destination_computer": h.dest_comp,
            "company": "acme",
            "connector": "teams",
            "registration": h.route_a.canonical_registration(),
            "reply_subject": rogue_reply,
            "correlation": "0123456789abcdef0123456789abcdef",
            "expires_at": (h.now + SignedDuration::from_secs(10)).to_string(),
            "msg_id": "conv:forged",
            "payload": [1, 2, 3]
        }))?;
        let rogue_sealed = h.rogue_x.seal(&forged_plain, &h.dst_x_a)?;
        h.rogue_client
            .core_client()
            .publish_with_reply(h.submit_a.clone(), rogue_reply, rogue_sealed.into())
            .await?;
        h.rogue_client.core_client().flush().await?;

        // 2. Expired submission sealed with genuine XKey.
        let stale_reply = relay_reply_subject(
            h.ingress_comp,
            "route-alpha",
            "fedcba9876543210fedcba9876543210",
        );
        let stale_plain = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "direction": "ingress_to_destination",
            "route": "route-alpha",
            "ingress_computer": h.ingress_comp,
            "destination_computer": h.dest_comp,
            "company": "acme",
            "connector": "teams",
            "registration": h.route_a.canonical_registration(),
            "reply_subject": stale_reply,
            "correlation": "fedcba9876543210fedcba9876543210",
            "expires_at": (h.now - SignedDuration::from_secs(5)).to_string(),
            "msg_id": "conv:stale",
            "payload": [4, 5, 6]
        }))?;
        let stale_sealed = h.in_x_a.seal(&stale_plain, &h.dst_x_a)?;
        h.ingress_client
            .core_client()
            .publish_with_reply(h.submit_a.clone(), stale_reply, stale_sealed.into())
            .await?;
        h.ingress_client.core_client().flush().await?;

        // 3. Send one genuine probe on the same subject to drain the FIFO queue
        //    deterministically without sleeping; only the genuine probe may be accepted.
        send_remote_submission(
            &h.ingress_client,
            &h.route_a,
            IngressRelayKeys {
                ingress_private_seed: &h.in_x_a.seed()?,
                ingress_public_key: &h.in_x_a.public_key(),
                destination_public_key: &h.dst_x_a.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:genuine-probe".to_owned(),
                payload: br#"{"id":"genuine-probe"}"#.to_vec(),
            },
            Instant::now() + Duration::from_secs(3),
            h.clock.as_ref(),
        )
        .await?;

        assert_eq!(
            accepted_a.load(Ordering::SeqCst),
            1,
            "forged and expired relay submissions must be ignored; only the genuine probe may be accepted"
        );

        stop_tx.send_replace(true);
        let _ = task_a.await;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

#[test]
fn remote_relay_deduplicates_retry_after_lost_acknowledgement()
-> Result<(), Box<dyn std::error::Error>> {
    let h = RemoteRelayHarness::start()?;
    let (stop_tx, stop_rx) = watch::channel(false);
    let accepted_a = Arc::new(AtomicUsize::new(0));
    let delay_flag = Arc::new(AtomicBool::new(true));
    let gate = BarrierGate::new();

    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let (ready_a_tx, ready_a_rx) = oneshot::channel();
        let task_a = tokio::spawn(serve_destination_route(
            h.dest_cluster_client.clone(),
            DestinationRelayRoute {
                target: h.route_a.identity(),
                destination_private_seed: h.dst_x_a.seed()?,
                destination_public_key: h.dst_x_a.public_key(),
                ingress_public_key: h.in_x_a.public_key(),
            },
            make_accept(
                Arc::clone(&accepted_a),
                h.dest_local_client.clone(),
                Some((Arc::clone(&delay_flag), Arc::clone(&gate))),
            ),
            Arc::clone(&h.clock),
            stop_rx.clone(),
            Some(ready_a_tx),
        ));
        ready_a_rx.await?;
        h.confirm_route_subscriptions().await?;

        // The destination holds the reply after JetStream confirms publication.
        let in_seed = h.in_x_a.seed()?;
        let in_pub = h.in_x_a.public_key();
        let dst_pub = h.dst_x_a.public_key();
        let first_attempt = send_remote_submission(
            &h.ingress_client,
            &h.route_a,
            IngressRelayKeys {
                ingress_private_seed: &in_seed,
                ingress_public_key: &in_pub,
                destination_public_key: &dst_pub,
            },
            AcceptedConversationSubmission {
                msg_id: "conv:lost-reply-1".to_owned(),
                payload: br#"{"id":"lost-reply-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_secs(3),
            h.clock.as_ref(),
        );
        // Drop the first reply listener while the acknowledgement is held.
        // A send failure before publication must end the wait too.
        let early_result = tokio::select! {
            result = first_attempt => Some(result),
            () = gate.started.notified() => None,
        };
        gate.release.notify_one();
        assert!(
            early_result.is_none(),
            "first submission ended before the acknowledgement was released: {early_result:?}"
        );

        // Retry with the identical msg_id after losing the first reply.
        send_remote_submission(
            &h.ingress_client,
            &h.route_a,
            IngressRelayKeys {
                ingress_private_seed: &h.in_x_a.seed()?,
                ingress_public_key: &h.in_x_a.public_key(),
                destination_public_key: &h.dst_x_a.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:lost-reply-1".to_owned(),
                payload: br#"{"id":"lost-reply-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_secs(3),
            h.clock.as_ref(),
        )
        .await?;

        assert_eq!(accepted_a.load(Ordering::SeqCst), 2);
        let info = h
            .dest_local_client
            .stream_info(CONVERSATIONS_STREAM)?
            .ok_or("missing conversations stream")?;
        assert_eq!(
            info.state.messages, 1,
            "duplicate retry after lost reply must collapse at JetStream deduplication"
        );

        stop_tx.send_replace(true);
        let _ = task_a.await;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

#[test]
fn get_handshake_returns_raw_challenge_for_handshake_kind_and_405_for_non_handshake_kind()
-> Result<(), Box<dyn std::error::Error>> {
    let h = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        // Handshake-capable route echoes raw challenge verbatim with text/plain + no-store.
        let ok_resp = h
            .http
            .get(format!(
                "{}/hooks/inbound/conversations/route-wa?hub.mode=subscribe&hub.verify_token=good-verify-token&hub.challenge=CHALLENGE-RAW-99",
                h.base_url
            ))
            .send()
            .await?;
        assert_eq!(ok_resp.status().as_u16(), 200);
        assert_eq!(
            ok_resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("text/plain; charset=utf-8")
        );
        assert_eq!(
            ok_resp
                .headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let body = ok_resp.text().await?;
        assert_eq!(body, "CHALLENGE-RAW-99", "challenge must have no trailing newline");

        // Wrong verify token returns 401 without echoing challenge or secret.
        let bad_resp = h
            .http
            .get(format!(
                "{}/hooks/inbound/conversations/route-wa?hub.mode=subscribe&hub.verify_token=wrong&hub.challenge=NO-ECHO-77",
                h.base_url
            ))
            .send()
            .await?;
        assert_eq!(bad_resp.status().as_u16(), 401);
        let bad_body = bad_resp.text().await?;
        assert!(!bad_body.contains("NO-ECHO-77"));
        assert!(!bad_body.contains("good-verify-token"));

        // Non-handshake route (Teams) continues returning 405 Method Not Allowed to GET.
        let teams_get = h
            .http
            .get(format!(
                "{}/hooks/inbound/conversations/route-alpha?hub.mode=subscribe&hub.verify_token=good-verify-token&hub.challenge=abc",
                h.base_url
            ))
            .send()
            .await?;
        assert_eq!(teams_get.status().as_u16(), 405);

        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

#[test]
fn multi_message_batch_delivery_retains_every_message_in_order_before_200()
-> Result<(), Box<dyn std::error::Error>> {
    let h = LocalIngressHarness::start(None)?;
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let resp = h
            .http
            .post(format!(
                "{}/hooks/inbound/conversations/route-wa",
                h.base_url
            ))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"batch":["m1","m2","m3"]}"#)
            .send()
            .await?;
        assert_eq!(resp.status().as_u16(), 200);

        let info = h
            .client
            .stream_info(CONVERSATIONS_STREAM)?
            .ok_or("missing conversations stream")?;
        assert_eq!(
            info.state.messages, 3,
            "every message in the batch must be retained on INSTRUKT_CONVERSATIONS before 200"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

/// What instrukt logs, every record as the text of its fields.
#[derive(Clone, Default)]
struct Logged(Arc<Mutex<String>>);

impl Visit for &Logged {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if let Ok(mut text) = self.0.lock() {
            *text += &format!("{field}={value:?} ");
        }
    }
}

impl tracing::Subscriber for Logged {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("instrukt")
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::Id {
        span.record(&mut &*self);
        tracing::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut &*self);
    }
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut &*self);
    }
    fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
    fn enter(&self, _: &tracing::Id) {}
    fn exit(&self, _: &tracing::Id) {}
}

/// The status of a sign-in return's answer. Each one must keep the address it
/// answered, which can hold a code, out of caches, referrers and sniffing.
fn private_answer(response: &reqwest::Response) -> u16 {
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
    ] {
        assert_eq!(
            response.headers().get(name).map(|v| v.as_bytes()),
            Some(value.as_bytes()),
            "{name} of {response:?}"
        );
    }
    response.status().as_u16()
}

#[test]
fn a_sign_in_return_is_taken_from_the_ingress_page_alone_and_the_first_one_stays()
-> Result<(), Box<dyn std::error::Error>> {
    let logged = Logged::default();
    let mut harness =
        tracing::subscriber::with_default(logged.clone(), || LocalIngressHarness::start(None))?;
    let address = format!(
        "{}/hooks/inbound/sign-in/0123456789abcdef0123456789abcdef",
        harness.base_url
    );
    let form = |origin: &str, body: reqwest::Body| {
        harness
            .http
            .post(&address)
            .header("Origin", origin)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
    };
    let own = "https://ingress.example.test";
    let kept = |client: &NatsClient| -> Result<u64, Box<dyn std::error::Error>> {
        Ok(client
            .stream_info("INSTRUKT_SIGN_IN")?
            .map_or(0, |info| info.state.messages))
    };
    let runtime = instrukt_outside::runtime::runtime()?;

    runtime.block_on(async {
        let put = harness.http.put(&address).send().await?;
        assert_eq!(private_answer(&put), 405);
        insta::assert_snapshot!(put.text().await?, @"GET or POST required");

        let foreign = "state=foreign-state&code=foreign-code&id_token=foreign-token";
        let foreign = form("https://evil.example", foreign.into()).send().await?;
        assert_eq!(private_answer(&foreign), 403);

        let scripted = harness
            .http
            .post(&address)
            .header("Origin", own)
            .header("Content-Type", "application/json")
            .body(r#"{"state":"st1","code":"cd1"}"#)
            .send()
            .await?;
        assert_eq!(private_answer(&scripted), 403);

        let without_code = "state=st1&error=access_denied&id_token=tok";
        assert_eq!(
            private_answer(&form(own, without_code.into()).send().await?),
            400
        );

        // Sent in pieces, a body declares no length: only reading it tells.
        let endless = format!("state=st1&code={}", "a".repeat(17 * 1024));
        let pieces = futures_util::stream::iter([Ok::<_, std::io::Error>(endless)]);
        let endless = form(own, reqwest::Body::wrap_stream(pieces))
            .header("Connection", "close")
            .send()
            .await?;
        assert_eq!(private_answer(&endless), 400);

        let stateless = form(own, "code=orphan".into()).send().await?;
        assert_eq!(private_answer(&stateless), 200);
        assert!(stateless.headers().contains_key("content-security-policy"));
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    assert_eq!(kept(&harness.client)?, 0);

    runtime.block_on(async {
        for turn in ["first", "second"] {
            let body = format!("state=one-state&code={turn}-code&id_token={turn}-token");
            assert_eq!(private_answer(&form(own, body.into()).send().await?), 200);
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    assert_eq!(kept(&harness.client)?, 1);
    let subject = format!("instrukt.signin.{}", sha256_hex(b"one-state"));
    let entry = harness
        .client
        .last_message("INSTRUKT_SIGN_IN", &subject)?
        .ok_or("no return is kept")?;
    let entry: serde_json::Value = serde_json::from_slice(&entry.payload)?;
    assert_eq!(entry["code"], "first-code");
    assert_eq!(entry["id_token"], "first-token");
    assert_eq!(entry["response_mode"], "fragment");

    harness.stop()?;
    let logged = logged.0.lock().map_err(|error| error.to_string())?;
    assert!(logged.contains("sign_in_return_post_refused"));
    for marker in ["foreign-", "one-state", "first-", "second-"] {
        assert!(
            !logged.contains(marker),
            "sign-in return marker {marker} appeared in captured log"
        );
    }
    Ok(())
}
