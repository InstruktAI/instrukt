//! Focused regression tests for jailed-runtime streaming, real local NATS
//! activity fan-out, and container-runtime error separation.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use instrukt_core::config::{
    COMPANY_SCHEMA_VERSION, Env, GLOBAL_SCHEMA_VERSION, JailedProviderCandidate, NatsSettings,
    PROJECT_SCHEMA_VERSION, SecretSource, SecretValue, set_secret_in,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_core::interfaces::CoreWiring;
use instrukt_core::publication::{SyncRequest, sync};
use instrukt_outside::CallMeter;
use instrukt_runner::jailed::{
    ActivityEvent, AttemptCallbacks, AttemptFailure, AttemptResult, AttemptSpec, ContainerDriver,
    GatewayRequest, JAILED_ACTIVITY_STREAM, JailedError, JailedRuntime, NullActivitySink,
    TurnAdmission, activity_subject, container_name, events_status_json, forward_request_streaming,
};
use instrukt_runner::transport::NatsClient;
use jiff::Timestamp;
use nkeys::KeyPair;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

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
    _dir: TempDir,
}

impl Drop for DisposableNats {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_local_nats(nkey_pub: &str) -> TestResult<DisposableNats> {
    let bin = find_nats_server()?;
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-jailed-nats-"))?;
    let js_dir = dir.path().join("js");
    fsx::create_dir_all(&js_dir)?;
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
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
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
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
        thread::sleep(Duration::from_millis(25));
    }
    Err("timed out waiting for nats-server".into())
}

fn setup_company_home(
    global_extra_yaml: &str,
    candidates_yaml: &str,
) -> TestResult<(TempDir, Home, ProjectSlug)> {
    let root = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-jailed-reg-"))?;
    let home = Home::at_user_home(root.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    fsx::write(
        home.global_config(),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nticks: off\n{global_extra_yaml}"),
    )?;

    let company = ProjectSlug::parse("acme")?;
    let company_dir = home.company_dir(&company);
    fsx::create_dir_all(&company_dir)?;
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.name", "Test"][..],
        &["config", "user.email", "test@example.test"][..],
    ] {
        let status = Command::new("git")
            .current_dir(&company_dir)
            .args(args)
            .status()?;
        assert!(status.success(), "git {args:?} failed");
    }
    fsx::write(
        company_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\nmodules: {{todos: false}}\n"
        ),
    )?;
    fsx::write(
        company_dir.join("company.yaml"),
        format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\njailed_runtime:\n  candidates:\n{candidates_yaml}"
        ),
    )?;
    fsx::create_dir_all(company_dir.join("docs/project/procedure"))?;
    fsx::write(company_dir.join("docs/project/index.yaml"), "listed: []\n")?;
    fsx::write(
        company_dir.join("docs/project/procedure/help-desk.md"),
        "---\ndescription: Help desk.\nvisibility: internal\njail:\n  tools:\n    - docs: get\n---\n# HelpDesk — Procedure\n\n## Goal\n\nAnswer visitors.\n\n## Preconditions\n\n- Message received.\n\n## Steps\n\n1. Reply.\n\n## Outputs\n\n- Answer.\n\n## Recovery\n\n- Escalate.\n",
    )?;
    for args in [&["add", "-A"][..], &["commit", "-m", "seed"][..]] {
        let status = Command::new("git")
            .current_dir(&company_dir)
            .args(args)
            .status()?;
        assert!(status.success(), "git {args:?} failed");
    }
    sync(&SyncRequest {
        home: &home,
        cwd: &company_dir,
        wiring: &CoreWiring::default(),
        now: Timestamp::now(),
    })?;
    Ok((root, home, company))
}

/// R1 + I1: proves `forward_request_streaming` delivers chunk 1 to `on_chunk`
/// BEFORE the upstream HTTP server finishes sending chunk 2, and records the
/// upstream request on `CallMeter`.
#[test]
fn gateway_streams_chunks_incrementally_before_upstream_completes_and_meters_call() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (release_tx, release_rx) = mpsc::channel::<()>();

    let server = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let mut req_buf = [0u8; 4096];
        let _ = sock.read(&mut req_buf);
        let head = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Transfer-Encoding: chunked\r\n",
            "\r\n",
        );
        sock.write_all(head.as_bytes()).unwrap();
        let chunk1 = b"data: {\"delta\":\"hello \"}\n\n";
        write!(sock, "{:x}\r\n", chunk1.len()).unwrap();
        sock.write_all(chunk1).unwrap();
        sock.write_all(b"\r\n").unwrap();
        sock.flush().unwrap();

        // Block until the client's `on_chunk` callback observes chunk 1!
        // If the gateway buffered the full response, this recv would time out.
        release_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("gateway must stream chunk 1 before waiting for EOF");

        let chunk2 = b"data: {\"delta\":\"world\"}\n\n";
        write!(sock, "{:x}\r\n", chunk2.len()).unwrap();
        sock.write_all(chunk2).unwrap();
        sock.write_all(b"\r\n0\r\n\r\n").unwrap();
        sock.flush().unwrap();
    });

    let candidate = JailedProviderCandidate {
        provider: "openai".into(),
        model: "gpt-4.1-mini".into(),
        api_key: "${OPENAI_KEY}".into(),
        base_url: Some(format!("http://{addr}")),
    };
    let key = SecretValue::new("sk-stream-test".to_owned());
    let meter = CallMeter::new();
    let mut head_status = 0u16;
    let mut chunks = Vec::<String>::new();
    let mut released = false;

    let failure = forward_request_streaming(
        &candidate,
        &key,
        &GatewayRequest {
            method: "POST".into(),
            path: "/v1/chat/completions".into(),
            headers: BTreeMap::new(),
            body: br#"{"model":"gpt-4.1-mini","stream":true}"#.to_vec(),
        },
        Some(&meter),
        |status, _headers| {
            head_status = status;
            Ok(())
        },
        |bytes| {
            let text = String::from_utf8_lossy(bytes).into_owned();
            if !released && text.contains("hello ") {
                released = true;
                release_tx.send(()).unwrap();
            }
            chunks.push(text);
            Ok(())
        },
    )
    .unwrap();

    server.join().unwrap();
    assert!(failure.is_none());
    assert_eq!(head_status, 200);
    assert!(released, "chunk 1 must arrive while stream is still open");
    let combined: String = chunks.concat();
    assert!(combined.contains("hello ") && combined.contains("world"));

    let snap = meter.drain();
    assert!(
        snap.counts
            .iter()
            .any(|b| b.caller == "jailed.gateway" && b.service == "openai" && b.count == 1),
        "expected metered gateway call, got {:?}",
        snap.counts
    );
}

/// R2: proves `JailedRuntime::run_turn` automatically provisions
/// `INSTRUKT_JAILED_ACTIVITY` (`instrukt.local.jailed.*.activity`) and publishes
/// live `ActivityEvent` frames to local NATS JetStream when configured.
#[test]
fn run_turn_publishes_live_activity_events_to_local_nats_jetstream() {
    let nats_kp = KeyPair::new_user();
    let nats_pub = nats_kp.public_key();
    let nats_seed = nats_kp.seed().unwrap();
    let nats = start_local_nats(&nats_pub).unwrap();
    let (_root, home, company) = setup_company_home(
        &format!(
            "nats:\n  local:\n    url: {}\n  seed: ${{NATS_SEED}}\n",
            nats.url
        ),
        "    - provider: google\n      model: gemini-2.5-flash\n      api_key: ${GOOGLE_KEY}\n",
    )
    .unwrap();
    set_secret_in(&home, &SecretSource::Machine, "NATS_SEED", &nats_seed).unwrap();
    set_secret_in(
        &home,
        &SecretSource::Company(company.clone()),
        "GOOGLE_KEY",
        "AIza-nats-test",
    )
    .unwrap();

    struct DeltaDriver;
    impl ContainerDriver for DeltaDriver {
        fn run_attempt(
            &self,
            spec: &AttemptSpec<'_>,
            callbacks: &mut dyn AttemptCallbacks,
        ) -> Result<AttemptResult, AttemptFailure> {
            callbacks.on_text_delta("Live ");
            callbacks.on_text_delta("NATS!");
            Ok(AttemptResult {
                container_id: container_name(spec.company, spec.procedure_id),
                reply_text: "Live NATS!".into(),
                streamed_any_text: true,
            })
        }
    }

    let runtime = JailedRuntime::new(
        home.clone(),
        Env::from_pairs(Vec::<(String, String)>::new()),
    )
    .with_driver(Arc::new(DeltaDriver));
    let proc_id = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();
    let visitor = TurnAdmission::visitor(company, "v-nats");
    let conv = runtime.open_conversation(&visitor, &proc_id).unwrap();
    let out = runtime
        .run_turn(&visitor, &conv, "req-nats-1", "Hello?", &NullActivitySink)
        .unwrap();
    assert_eq!(out.reply_text, "Live NATS!");

    // Read back the published frames directly from local JetStream stream
    // `INSTRUKT_JAILED_ACTIVITY` on `instrukt.local.jailed.<conv>.activity`.
    let subject = activity_subject(conv.as_str());
    let client = NatsClient::connect_local(&NatsSettings {
        local: nats.url.clone(),
        cluster: None,
        seed: nats_seed,
    })
    .unwrap();
    let js = client.jetstream().clone();
    let events: Vec<ActivityEvent> = instrukt_outside::runtime::block_on(async move {
        let stream = js.get_stream(JAILED_ACTIVITY_STREAM).await.unwrap();
        let consumer = stream
            .create_consumer(async_nats::jetstream::consumer::pull::Config {
                filter_subject: subject,
                deliver_policy: async_nats::jetstream::consumer::DeliverPolicy::All,
                ..Default::default()
            })
            .await
            .unwrap();
        let mut batch = consumer
            .fetch()
            .max_messages(10)
            .expires(Duration::from_secs(2))
            .messages()
            .await
            .unwrap();
        let mut collected = Vec::new();
        while let Some(Ok(msg)) = batch.next().await {
            let ev: ActivityEvent = serde_json::from_slice(&msg.payload).unwrap();
            collected.push(ev);
        }
        collected
    })
    .unwrap();

    assert!(
        events
            .iter()
            .any(|e| matches!(e, ActivityEvent::Working { .. })),
        "expected Working frame on NATS, got {events:?}"
    );
    let deltas: String = events
        .iter()
        .filter_map(|e| match e {
            ActivityEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, "Live NATS!");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ActivityEvent::Completed { .. })),
        "expected Completed frame on NATS, got {events:?}"
    );
}

/// R3: proves Docker / jail-image runtime failures return
/// `JailedError::ContainerRuntime` immediately on attempt 1 without failing
/// over through other API-key candidates or raising a misleading
/// `CandidatesExhausted` credential alert.
#[test]
fn container_runtime_failure_does_not_open_candidates_exhausted_or_retry_api_keys() {
    let (_root, home, company) = setup_company_home(
        "",
        "    - provider: google\n      model: gemini-2.5-flash\n      api_key: ${GOOGLE_KEY}\n    - provider: openrouter\n      model: google/gemini-2.5-flash\n      api_key: ${OR_KEY}\n",
    )
    .unwrap();
    set_secret_in(
        &home,
        &SecretSource::Company(company.clone()),
        "GOOGLE_KEY",
        "AIza-r3-key",
    )
    .unwrap();
    set_secret_in(
        &home,
        &SecretSource::Company(company.clone()),
        "OR_KEY",
        "sk-or-r3-key",
    )
    .unwrap();

    struct BrokenDockerDriver(Arc<AtomicUsize>);
    impl ContainerDriver for BrokenDockerDriver {
        fn run_attempt(
            &self,
            _spec: &AttemptSpec<'_>,
            _callbacks: &mut dyn AttemptCallbacks,
        ) -> Result<AttemptResult, AttemptFailure> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(AttemptFailure::container_runtime(
                "docker daemon unavailable: Cannot connect to the Docker daemon",
            ))
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = JailedRuntime::new(
        home.clone(),
        Env::from_pairs(Vec::<(String, String)>::new()),
    )
    .with_driver(Arc::new(BrokenDockerDriver(Arc::clone(&calls))));
    let proc_id = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();
    let visitor = TurnAdmission::visitor(company, "v-r3");
    let conv = runtime.open_conversation(&visitor, &proc_id).unwrap();

    let err = runtime
        .run_turn(&visitor, &conv, "req-r3", "Hello", &NullActivitySink)
        .unwrap_err();
    assert!(
        matches!(err, JailedError::ContainerRuntime(_)),
        "expected ContainerRuntime error, got {err:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "must not retry remaining API-key candidates on container runtime error"
    );
    let open = events_status_json(&home)["open_failure_episodes"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(
        open, 0,
        "container runtime failure must not open misleading credential/exhaustion episodes"
    );
}
