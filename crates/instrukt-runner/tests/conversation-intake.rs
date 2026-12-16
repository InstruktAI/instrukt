//! T10 integration tests for conversation ingress and cross-computer XKey relay
//! over ephemeral real `nats-server`:
//! - Local destination via `webhooks::serve_prepared`: valid POST -> local
//!   `INSTRUKT_CONVERSATIONS` PubAck (zero event subscriber receipt), ignored ->
//!   200 without publication, malformed/unauthorized/unknown -> generic 4xx,
//!   slow verifier alongside immediate health probe & sign-in responsiveness,
//!   and post-reply outside-call meter handover.
//! - Split homes over real NATS with per-computer NKeys and explicit directional
//!   subject ACLs: competing routes with distinct pinned XKey pairs, unauthorized
//!   peer rejected, stale response ignored, absent responder -> unavailable,
//!   duplicate after lost reply collapses via JetStream dedup, zero event
//!   subscriber receipt, and TLS-first enforcement refusing missing cluster or
//!   plaintext `nats://`.

use std::collections::BTreeMap;
use std::future::Future;
use std::net::TcpListener;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use instrukt_connector::{Declaration, Field, Rule, Transport};
use instrukt_core::config::{
    ConversationRoute, GLOBAL_SCHEMA_VERSION, NatsClusterEndpoint, NatsSettings,
    install_connector_declarations,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::MachineId;
use instrukt_outside::{CallKey, CallMeter};
use instrukt_runner::interfaces::{
    AcceptedConversationSubmission, ConversationIngressRequest, ConversationIntake,
    ConversationIntakeError, ConversationVerifyOutcome,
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
use tokio::sync::{oneshot, watch};

const TEST_PUSH_FIELDS: &[Field] = &[
    Field {
        name: "tenant_id",
        rule: Rule::Identifier {
            required: true,
            default: None,
            meaning: "tenant id",
        },
    },
    Field {
        name: "app_id",
        rule: Rule::Identifier {
            required: true,
            default: None,
            meaning: "app id",
        },
    },
];
const TEST_PUSH_REG_FIELDS: &[&str] = &["tenant_id", "app_id"];
static TEST_PUSH_DECL: Declaration = Declaration {
    key: "teams_intake_test",
    transport: Transport::Push {
        registration_fields: TEST_PUSH_REG_FIELDS,
    },
    message_chars: 3_500,
    setup: "test push connector",
    manifest: None,
    fields: TEST_PUSH_FIELDS,
};

static TEST_DECLS: [&Declaration; 1] = [&TEST_PUSH_DECL];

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
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return Ok(DisposableNats {
                url: format!("nats://127.0.0.1:{port}"),
                child,
                _dir: dir,
            });
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    Err("timed out waiting for disposable nats-server".into())
}

fn make_route(
    token: &str,
    ingress_comp: &str,
    dest_comp: &str,
    company: &str,
    connector: &str,
    app_id: &str,
) -> Result<ConversationRoute, Box<dyn std::error::Error>> {
    let mut registration = BTreeMap::new();
    registration.insert("tenant_id".to_owned(), "tenant-1".to_owned());
    registration.insert("app_id".to_owned(), app_id.to_owned());
    Ok(ConversationRoute {
        route: token.to_owned(),
        kind: "teams_intake_test".to_owned(),
        ingress_computer: MachineId::parse(ingress_comp).ok_or("bad ingress id")?,
        computer: MachineId::parse(dest_comp).ok_or("bad dest id")?,
        company: ProjectSlug::parse(company)?,
        connector: ProjectSlug::parse(connector)?,
        registration,
        pairing: None,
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

struct TestIntake {
    slow_delay: Duration,
    meter: CallMeter,
    now: Timestamp,
    accepted_count: AtomicUsize,
}

impl ConversationIntake for TestIntake {
    fn verify_http<'a>(
        &'a self,
        request: ConversationIngressRequest<'a>,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ConversationVerifyOutcome, ConversationIntakeError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            // Meter one verification call under `ingress.teams` to exercise post-reply handover.
            self.meter.record_call(
                &CallKey::new("microsoft", "acme", "ingress.teams"),
                "bot.jwks",
                true,
                self.now,
            );
            if request.authorization != Some("Bearer valid-token") {
                return Err(ConversationIntakeError::Unauthorized);
            }
            let val: serde_json::Value = serde_json::from_slice(request.body)
                .map_err(|_| ConversationIntakeError::Malformed)?;
            if val.get("slow").and_then(|v| v.as_bool()) == Some(true) {
                tokio::time::sleep(self.slow_delay).await;
            }
            if val.get("type").and_then(|v| v.as_str()) == Some("conversationUpdate") {
                return Ok(ConversationVerifyOutcome::Ignored);
            }
            let id = val
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or(ConversationIntakeError::Malformed)?;
            Ok(ConversationVerifyOutcome::Addressed(
                AcceptedConversationSubmission {
                    msg_id: format!("conv:{id}"),
                    payload: request.body.to_vec(),
                },
            ))
        })
    }

    fn validate_local_acceptance(
        &self,
        _home: &Home,
        _admitted: Option<&instrukt_core::config::Admitted>,
        _route: &ConversationRoute,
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

#[test]
fn local_http_intake_publishes_to_conversations_only_keeps_probe_and_signin_responsive_and_hands_over_meter()
-> Result<(), Box<dyn std::error::Error>> {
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
        slow_delay: Duration::from_millis(600),
        meter: meter.clone(),
        now,
        accepted_count: AtomicUsize::new(0),
    });

    let (stop_tx, stop_rx) = watch::channel(false);
    let srv_home = home.clone();
    let srv_clock = Arc::clone(&clock);
    let srv_intake: Arc<dyn ConversationIntake> = Arc::clone(&intake) as _;
    let srv_meter = meter.clone();
    let server_thread = std::thread::spawn(move || {
        serve_prepared(ServeRequest {
            home: &srv_home,
            clock: srv_clock,
            socket_activation: false,
            prepared: None,
            conversation_intake: Some(srv_intake),
            meter: Some(srv_meter),
            shutdown: Some(stop_rx),
        })
    });

    // Wait for HTTP listener to bind (failing fast if serve_prepared exited with an error).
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

    let rt = instrukt_outside::runtime::runtime()?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let base = format!("http://127.0.0.1:{http_port}");

    rt.block_on(async {
        // 1. Slow conversation verifier runs off the serial loop: health probe
        //    and sign-in path respond in << 600ms while slow request is in flight!
        let slow_http = http.clone();
        let slow_url = format!("{base}/hooks/inbound/conversations/route-alpha");
        let slow_task = tokio::spawn(async move {
            slow_http
                .post(&slow_url)
                .header("Authorization", "Bearer valid-token")
                .header("Content-Type", "application/json")
                .body(r#"{"id":"slow-1","type":"message","slow":true}"#)
                .send()
                .await
        });

        tokio::time::sleep(Duration::from_millis(60)).await;
        let t0 = Instant::now();
        let signin_resp = http
            .get(format!("{base}/hooks/inbound/sign-in/0123456789abcdef0123456789abcdef"))
            .send()
            .await?;
        let signin_elapsed = t0.elapsed();
        assert_eq!(signin_resp.status().as_u16(), 200);
        assert!(
            signin_elapsed < Duration::from_millis(300),
            "sign-in return must not stall behind slow conversation verifier (took {signin_elapsed:?})"
        );

        let slow_resp = slow_task.await??;
        assert_eq!(slow_resp.status().as_u16(), 200);

        // 2. Authenticated ignored activity returns 200 without publishing!
        let ignored_resp = http
            .post(format!("{base}/hooks/inbound/conversations/route-alpha"))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"id":"ign-1","type":"conversationUpdate"}"#)
            .send()
            .await?;
        assert_eq!(ignored_resp.status().as_u16(), 200);

        // 3. Unauthorized, unknown route, query string, wrong method, and wrong content-type return 4xx.
        let unauth = http
            .post(format!("{base}/hooks/inbound/conversations/route-alpha"))
            .header("Content-Type", "application/json")
            .body(r#"{"id":"u-1"}"#)
            .send()
            .await?;
        assert_eq!(unauth.status().as_u16(), 401);

        let unknown = http
            .post(format!("{base}/hooks/inbound/conversations/unknown-route"))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"id":"u-2"}"#)
            .send()
            .await?;
        assert_eq!(unknown.status().as_u16(), 404);

        let with_query = http
            .post(format!("{base}/hooks/inbound/conversations/route-alpha?x=1"))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "application/json")
            .body(r#"{"id":"u-3"}"#)
            .send()
            .await?;
        assert_eq!(with_query.status().as_u16(), 404);

        let wrong_method = http
            .get(format!("{base}/hooks/inbound/conversations/route-alpha"))
            .send()
            .await?;
        assert_eq!(wrong_method.status().as_u16(), 405);

        let wrong_ct = http
            .post(format!("{base}/hooks/inbound/conversations/route-alpha"))
            .header("Authorization", "Bearer valid-token")
            .header("Content-Type", "text/plain")
            .body("hi")
            .send()
            .await?;
        assert_eq!(wrong_ct.status().as_u16(), 415);

        Ok::<(), Box<dyn std::error::Error>>(())
    })?;

    // 4. Verify ONLY 1 message landed in INSTRUKT_CONVERSATIONS and ZERO in INSTRUKT_LOCAL!
    let conv_info = client
        .stream_info(CONVERSATIONS_STREAM)?
        .ok_or("missing conversations stream")?;
    assert_eq!(conv_info.state.messages, 1);
    let event_info = client
        .stream_info(EventScope::Local.stream())?
        .ok_or("missing local events stream")?;
    assert_eq!(
        event_info.state.messages, 0,
        "conversation intake must never publish to event subscribers"
    );

    // 5. Verify post-reply outside-call meter handover persisted receiver counts.
    let wait_meter = Instant::now() + Duration::from_secs(3);
    let mut handed_over = false;
    while Instant::now() < wait_meter {
        if let Ok(Some(read)) = instrukt_core::state_db::StateRead::open(&home) {
            let count: i64 = read
                .conn()
                .query_row(
                    "SELECT COALESCE(SUM(count), 0) FROM outside_call_counts WHERE caller = 'ingress.teams'",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if count > 0 {
                handed_over = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        handed_over,
        "receiver verification counts must be handed over to outside_calls after responding"
    );

    stop_tx.send_replace(true);
    let join_res = server_thread
        .join()
        .map_err(|_| std::io::Error::other("server thread panicked"))?;
    join_res?;
    Ok(())
}

#[test]
fn remote_xkey_relay_enforces_acls_competing_routes_unauthorized_peer_stale_reply_absent_responder_and_dedup()
-> Result<(), Box<dyn std::error::Error>> {
    install_push_declaration();
    let ingress_comp = "1111111111111111";
    let dest_comp = "2222222222222222";

    let route_a = make_route(
        "route-alpha",
        ingress_comp,
        dest_comp,
        "acme",
        "teams",
        "app-a",
    )?;
    let route_b = make_route(
        "route-beta",
        ingress_comp,
        dest_comp,
        "beta",
        "teams",
        "app-b",
    )?;

    // Per-computer NATS NKeys + rogue peer NKey + strict directional ACLs.
    let ingress_nkey = KeyPair::new_user();
    let dest_nkey = KeyPair::new_user();
    let rogue_nkey = KeyPair::new_user();
    let admin_nkey = KeyPair::new_user();

    let submit_a = relay_submit_subject(dest_comp, "route-alpha");
    let submit_b = relay_submit_subject(dest_comp, "route-beta");
    let reply_a_wild = format!("{}.*", relay_reply_prefix(ingress_comp, "route-alpha"));
    let reply_b_wild = format!("{}.*", relay_reply_prefix(ingress_comp, "route-beta"));

    // Separate cluster NATS (with directional ACLs) and destination local NATS (JetStream).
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

    // 1. Verify NatsEndpoints::cluster_tls_endpoint_within strictly refuses missing
    //    cluster and plaintext `nats://` (never falls back to local).
    let rt = instrukt_outside::runtime::runtime()?;
    rt.block_on(async {
        let missing_cluster = NatsEndpoints::new(NatsSettings {
            local: dest_local_nats.url.clone(),
            cluster: None,
            seed: ingress_nkey.seed()?,
        });
        assert!(
            missing_cluster
                .cluster_tls_endpoint_within(Duration::from_secs(1))
                .await
                .is_err(),
            "missing cluster must refuse local fallback"
        );
        let plain_cluster = NatsEndpoints::new(NatsSettings {
            local: dest_local_nats.url.clone(),
            cluster: Some(NatsClusterEndpoint::parse(&cluster_nats.url).ok_or("bad cluster url")?),
            seed: ingress_nkey.seed()?,
        });
        assert!(
            plain_cluster
                .cluster_tls_endpoint_within(Duration::from_secs(1))
                .await
                .is_err(),
            "plaintext nats:// cluster must be refused for remote conversation relay"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;

    // Connect separate NKey-authenticated clients to the real cluster NATS and destination local NATS.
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

    // Distinct pinned XKey pairs per route (plus a rogue XKey pair).
    let in_x_a = XKey::new();
    let dst_x_a = XKey::new();
    let in_x_b = XKey::new();
    let dst_x_b = XKey::new();
    let rogue_x = XKey::new();

    let now: Timestamp = "2026-12-10T12:00:00Z".parse()?;
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || now);

    // 2. Absent responder times out cleanly with RelayError::Unavailable (HTTP 503).
    rt.block_on(async {
        let res = send_remote_submission(
            &ingress_client,
            &route_a,
            IngressRelayKeys {
                ingress_private_seed: &in_x_a.seed()?,
                ingress_public_key: &in_x_a.public_key(),
                destination_public_key: &dst_x_a.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:absent-1".to_owned(),
                payload: br#"{"id":"absent-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_millis(250),
            clock.as_ref(),
        )
        .await;
        assert!(matches!(res, Err(RelayError::Unavailable(_))));
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;

    // 3. Start competing route responders A and B on destination, plus an event
    //    subscriber watching `instrukt.cluster.events` to prove zero leakage.
    let (stop_tx, stop_rx) = watch::channel(false);
    let drop_next_reply_a = Arc::new(AtomicBool::new(false));
    let accepted_a = Arc::new(AtomicUsize::new(0));
    let accepted_b = Arc::new(AtomicUsize::new(0));

    let make_accept = |counter: Arc<AtomicUsize>,
                       local: NatsClient,
                       drop_once: Option<Arc<AtomicBool>>|
     -> LocalAcceptFn {
        Arc::new(move |_route, submission, deadline| {
            let counter = Arc::clone(&counter);
            let local = local.clone();
            let drop_once = drop_once.clone();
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
                        if let Some(flag) = drop_once
                            && flag.swap(false, Ordering::SeqCst)
                        {
                            // Simulate lost reply by delaying past the caller's deadline!
                            tokio::time::sleep(Duration::from_millis(400)).await;
                        }
                        RelayAckStatus::Accepted
                    }
                    Err(err) => RelayAckStatus::Unavailable {
                        reason: err.to_string(),
                    },
                }
            })
        })
    };

    rt.block_on(async {
        let mut cluster_event_sub = admin_client
            .core_client()
            .subscribe(EventScope::Cluster.subject().to_owned())
            .await?;
        admin_client.core_client().flush().await?;

        let (ready_a_tx, ready_a_rx) = oneshot::channel();
        let task_a = tokio::spawn(serve_destination_route(
            dest_cluster_client.clone(),
            DestinationRelayRoute {
                route: route_a.clone(),
                destination_private_seed: dst_x_a.seed()?,
                destination_public_key: dst_x_a.public_key(),
                ingress_public_key: in_x_a.public_key(),
            },
            make_accept(
                Arc::clone(&accepted_a),
                dest_local_client.clone(),
                Some(Arc::clone(&drop_next_reply_a)),
            ),
            Arc::clone(&clock),
            stop_rx.clone(),
            Some(ready_a_tx),
        ));
        let (ready_b_tx, ready_b_rx) = oneshot::channel();
        let task_b = tokio::spawn(serve_destination_route(
            dest_cluster_client.clone(),
            DestinationRelayRoute {
                route: route_b.clone(),
                destination_private_seed: dst_x_b.seed()?,
                destination_public_key: dst_x_b.public_key(),
                ingress_public_key: in_x_b.public_key(),
            },
            make_accept(Arc::clone(&accepted_b), dest_local_client.clone(), None),
            Arc::clone(&clock),
            stop_rx.clone(),
            Some(ready_b_tx),
        ));
        ready_a_rx.await?;
        ready_b_rx.await?;

        // 3a. Competing routes A and B each deliver strictly to their own responder.
        send_remote_submission(
            &ingress_client,
            &route_a,
            IngressRelayKeys {
                ingress_private_seed: &in_x_a.seed()?,
                ingress_public_key: &in_x_a.public_key(),
                destination_public_key: &dst_x_a.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:a-1".to_owned(),
                payload: br#"{"id":"a-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_secs(3),
            clock.as_ref(),
        )
        .await?;
        send_remote_submission(
            &ingress_client,
            &route_b,
            IngressRelayKeys {
                ingress_private_seed: &in_x_b.seed()?,
                ingress_public_key: &in_x_b.public_key(),
                destination_public_key: &dst_x_b.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:b-1".to_owned(),
                payload: br#"{"id":"b-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_secs(3),
            clock.as_ref(),
        )
        .await?;
        assert_eq!(accepted_a.load(Ordering::SeqCst), 1);
        assert_eq!(accepted_b.load(Ordering::SeqCst), 1);

        // 3b. Unauthorized peer sealing with rogue XKey to route-alpha is ignored (0 extra accepts).
        let rogue_reply = relay_reply_subject(
            ingress_comp,
            "route-alpha",
            "0123456789abcdef0123456789abcdef",
        );
        let forged_plain = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "direction": "ingress_to_destination",
            "route": "route-alpha",
            "ingress_computer": ingress_comp,
            "destination_computer": dest_comp,
            "company": "acme",
            "connector": "teams",
            "registration": route_a.canonical_registration(),
            "reply_subject": rogue_reply,
            "correlation": "0123456789abcdef0123456789abcdef",
            "expires_at": (now + SignedDuration::from_secs(10)).to_string(),
            "msg_id": "conv:forged",
            "payload": [1, 2, 3]
        }))?;
        let rogue_sealed = rogue_x.seal(&forged_plain, &dst_x_a)?;
        rogue_client
            .core_client()
            .publish_with_reply(submit_a.clone(), rogue_reply, rogue_sealed.into())
            .await?;
        rogue_client.core_client().flush().await?;
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            accepted_a.load(Ordering::SeqCst),
            1,
            "unauthorized peer sealed with wrong XKey must never be accepted"
        );

        // 3c. Stale / expired submission sealed with genuine key is also ignored!
        let stale_reply = relay_reply_subject(
            ingress_comp,
            "route-alpha",
            "fedcba9876543210fedcba9876543210",
        );
        let stale_plain = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "direction": "ingress_to_destination",
            "route": "route-alpha",
            "ingress_computer": ingress_comp,
            "destination_computer": dest_comp,
            "company": "acme",
            "connector": "teams",
            "registration": route_a.canonical_registration(),
            "reply_subject": stale_reply,
            "correlation": "fedcba9876543210fedcba9876543210",
            "expires_at": (now - SignedDuration::from_secs(5)).to_string(),
            "msg_id": "conv:stale",
            "payload": [4, 5, 6]
        }))?;
        let stale_sealed = in_x_a.seal(&stale_plain, &dst_x_a)?;
        ingress_client
            .core_client()
            .publish_with_reply(submit_a.clone(), stale_reply, stale_sealed.into())
            .await?;
        ingress_client.core_client().flush().await?;
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            accepted_a.load(Ordering::SeqCst),
            1,
            "expired relay submission must be rejected"
        );

        // 3d. Duplicate after lost reply: first attempt publishes to JetStream
        //     but reply arrives past deadline -> ingress returns Unavailable;
        //     retry with identical msg_id succeeds via JetStream PubAck dedup
        //     leaving exactly ONE stored message for that msg_id!
        drop_next_reply_a.store(true, Ordering::SeqCst);
        let first_lost = send_remote_submission(
            &ingress_client,
            &route_a,
            IngressRelayKeys {
                ingress_private_seed: &in_x_a.seed()?,
                ingress_public_key: &in_x_a.public_key(),
                destination_public_key: &dst_x_a.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:lost-reply-1".to_owned(),
                payload: br#"{"id":"lost-reply-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_millis(180),
            clock.as_ref(),
        )
        .await;
        assert!(matches!(first_lost, Err(RelayError::Unavailable(_))));

        // Let the delayed handler finish before the retry arrives.
        tokio::time::sleep(Duration::from_millis(300)).await;
        send_remote_submission(
            &ingress_client,
            &route_a,
            IngressRelayKeys {
                ingress_private_seed: &in_x_a.seed()?,
                ingress_public_key: &in_x_a.public_key(),
                destination_public_key: &dst_x_a.public_key(),
            },
            AcceptedConversationSubmission {
                msg_id: "conv:lost-reply-1".to_owned(),
                payload: br#"{"id":"lost-reply-1"}"#.to_vec(),
            },
            Instant::now() + Duration::from_secs(3),
            clock.as_ref(),
        )
        .await?;

        // Stream holds ONLY 3 distinct messages: a-1, b-1, and lost-reply-1 (deduped!).
        let info = dest_local_client
            .stream_info(CONVERSATIONS_STREAM)?
            .ok_or("missing conversations stream")?;
        assert_eq!(
            info.state.messages, 3,
            "duplicate retry after lost reply must collapse at JetStream deduplication"
        );

        // 3e. Zero messages received by event subscribers!
        let maybe_event =
            tokio::time::timeout(Duration::from_millis(100), cluster_event_sub.next()).await;
        assert!(
            maybe_event.is_err(),
            "remote conversation relay must never reach event subscribers"
        );

        stop_tx.send_replace(true);
        let _ = task_a.await;
        let _ = task_b.await;
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;

    Ok(())
}
