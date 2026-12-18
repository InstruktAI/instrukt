//! Product feedback configuration, sender, ingress, nightly curation, and local
//! binding lifecycle integration checks
//! (`project/instrukt/spec/feature/runner/product-feedback`).

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use crate::common::TestEnv;
use crate::common::nats::TlsTestPki;
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::home::Home;
use instrukt_todos::activity::{ActionOutcome, ActivityStore, GovernedAction};

#[derive(Debug, Clone)]
struct CapturedPost {
    #[cfg(target_os = "linux")]
    method: String,
    #[cfg(target_os = "linux")]
    url: String,
    #[cfg(target_os = "linux")]
    headers: Vec<(String, String)>,
    #[cfg(target_os = "linux")]
    body: Vec<u8>,
}

struct FeedbackStub {
    port: u16,
    requests: Arc<Mutex<Vec<CapturedPost>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl FeedbackStub {
    fn start(
        status: u16,
        extra_headers: Vec<(String, String)>,
        reply_body: String,
    ) -> anyhow::Result<Self> {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0")
                .map_err(|err| anyhow::anyhow!("bind loopback feedback stub: {err}"))?,
        );
        let port = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| anyhow::anyhow!("stub IP address missing"))?
            .port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let reqs_bg = Arc::clone(&requests);
        let stop_bg = Arc::clone(&stop);
        let server_bg = Arc::clone(&server);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::SeqCst) {
                match server_bg.recv_timeout(Duration::from_millis(25)) {
                    Ok(Some(mut req)) => {
                        #[cfg(target_os = "linux")]
                        let post = {
                            let method = req.method().to_string();
                            let url = req.url().to_owned();
                            let headers = req
                                .headers()
                                .iter()
                                .map(|h| {
                                    (
                                        h.field.as_str().as_str().to_ascii_lowercase(),
                                        h.value.as_str().to_owned(),
                                    )
                                })
                                .collect::<Vec<_>>();
                            let mut body = Vec::new();
                            let _ = req.as_reader().read_to_end(&mut body);
                            CapturedPost {
                                method,
                                url,
                                headers,
                                body,
                            }
                        };
                        #[cfg(not(target_os = "linux"))]
                        let post = {
                            let mut body = Vec::new();
                            let _ = req.as_reader().read_to_end(&mut body);
                            CapturedPost {}
                        };
                        reqs_bg
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(post);
                        let mut resp = tiny_http::Response::from_string(reply_body.clone())
                            .with_status_code(status);
                        for (name, value) in &extra_headers {
                            if let Ok(h) =
                                tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes())
                            {
                                resp.add_header(h);
                            }
                        }
                        let _ = req.respond(resp);
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            port,
            requests,
            stop,
            handle: Some(handle),
        })
    }

    fn captured(&self) -> Vec<CapturedPost> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for FeedbackStub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn invalid_patch_preserves_active_sender() -> anyhow::Result<()> {
    let env = TestEnv::new();
    env.run(env.home(), ["config", "init", "--global"])
        .success();

    let rev = String::from_utf8(
        env.run(env.home(), ["config", "get", "--revision", "--global"])
            .success()
            .get_output()
            .stdout
            .clone(),
    )?;
    let rev = rev.trim();

    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            rev,
            "--yaml",
            "feedback:\n  destination: https://collector.example.test/hooks/inbound/feedback?tag=a\n",
        ],
    )
    .success();

    let rev2 = String::from_utf8(
        env.run(env.home(), ["config", "get", "--revision", "--global"])
            .success()
            .get_output()
            .stdout
            .clone(),
    )?;
    let rev2 = rev2.trim();

    // A patch introducing an invalid non-HTTPS destination or unresolved secret is refused
    // against the resulting full document, leaving the active valid sender untouched.
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            rev2,
            "--yaml",
            "feedback:\n  destination: http://127.0.0.1:8080/feedback\n",
        ],
    )
    .failure();

    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            rev2,
            "--yaml",
            "feedback:\n  secret: '${MISSING_FEEDBACK_SECRET}'\n",
        ],
    )
    .failure();

    let active = String::from_utf8(
        env.run(
            env.home(),
            ["config", "get", "feedback.destination", "--global"],
        )
        .success()
        .get_output()
        .stdout
        .clone(),
    )?;
    assert_eq!(
        active.trim(),
        "https://collector.example.test/hooks/inbound/feedback?tag=a"
    );

    let rev_after = String::from_utf8(
        env.run(env.home(), ["config", "get", "--revision", "--global"])
            .success()
            .get_output()
            .stdout
            .clone(),
    )?;
    assert_eq!(rev_after.trim(), rev2);
    Ok(())
}

#[test]
fn disabled_feedback_door_command_enables_upstream() -> anyhow::Result<()> {
    let env = TestEnv::new();
    env.run(env.home(), ["config", "init", "--global"])
        .success();

    let disabled = env
        .run(
            env.home(),
            ["feedback", "--text", "generalized workflow friction note"],
        )
        .failure();
    let stderr = String::from_utf8_lossy(&disabled.get_output().stderr);
    insta::assert_snapshot!("disabled", stderr);

    // Execute the exact `--yaml '...'` operand printed in the disabled door.
    let yaml_arg = stderr
        .split("--yaml '")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .ok_or_else(|| anyhow::anyhow!("disabled door missing --yaml argument: {stderr}"))?;
    let rev = String::from_utf8(
        env.run(env.home(), ["config", "get", "--revision", "--global"])
            .success()
            .get_output()
            .stdout
            .clone(),
    )?;
    env.run(
        env.home(),
        [
            "config",
            "patch",
            "--global",
            "--revision",
            rev.trim(),
            "--yaml",
            yaml_arg,
        ],
    )
    .success();

    let home = Home::at_user_home(env.home().to_path_buf());
    match instrukt_core::config::inspect_global_feedback_sender(&home)? {
        instrukt_core::config::FeedbackAdmission::Admitted(cfg) => {
            assert_eq!(
                cfg.destination().as_str(),
                instrukt_core::config::UPSTREAM_FEEDBACK_URL
            );
        }
        other => anyhow::bail!("expected upstream sender after door patch, got: {other:?}"),
    }
    Ok(())
}

#[test]
fn focused_builder_feedback_refusal_snapshot() -> anyhow::Result<()> {
    let env = TestEnv::new();
    let repo = crate::fixtures::documented::project(&env, "demo", &[]);
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\n"
        ),
    );
    crate::fixtures::documented::sync(&env, &repo);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
    )?;
    let home = Home::at_user_home(env.home().to_path_buf());
    {
        let mut db = instrukt_core::state_db::StateDb::open(&home)?;
        db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
            tx.execute(
                "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('build-snap','sdlc/procedure/handler','project:demo',1,'build-snap',?1,?2,'{}','t3:builder-snap')",
                instrukt_core::state_db::rusqlite::params![
                    repo.path().to_string_lossy(),
                    r#"{"role":"builder"}"#
                ],
            )
            .map_err(instrukt_core::state_db::StateDbError::sqlite(&home.state_db_file()))?;
            Ok(())
        })?;
    }
    let refused = env
        .instrukt(repo.path())
        .env("T3CODE_THREAD_ID", "builder-snap")
        .args(["feedback", "--text", "note from focused builder"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "refused",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
    Ok(())
}

#[test]
fn untrusted_collector_receives_no_note() -> anyhow::Result<()> {
    let env = TestEnv::new();
    let stub = FeedbackStub::start(202, vec![], "accepted".into())?;
    let pki = TlsTestPki::new();
    let proxy = pki.untrusted_proxy(stub.port, "localhost");

    std::fs::create_dir_all(env.instrukt_home())?;
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nfeedback:\n  destination: 'https://localhost:{}/hooks/inbound/feedback'\n",
            proxy.port
        ),
    )?;

    env.instrukt(env.home())
        .env("SSL_CERT_FILE", pki.ca_cert_path())
        .args(["feedback", "--text", "untrusted tls test note"])
        .assert()
        .failure();

    assert!(
        stub.captured().is_empty(),
        "untrusted collector must never receive the observation"
    );
    Ok(())
}

#[test]
fn failure_output_omits_bearer() -> anyhow::Result<()> {
    let env = TestEnv::new();
    let stub = FeedbackStub::start(202, vec![], "accepted".into())?;
    let pki = TlsTestPki::new();
    let proxy = pki.untrusted_proxy(stub.port, "localhost");
    let bearer = "fb_super_secret_bearer_token_998877";
    let note = "unique_private_observation_marker_445566";
    let query_marker = "secret_query_tag_776655";

    let home = Home::at_user_home(env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "FEEDBACK_BEARER", bearer)?;
    std::fs::create_dir_all(env.instrukt_home())?;
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nfeedback:\n  destination: 'https://localhost:{}/hooks/inbound/feedback?tag={query_marker}'\n  secret: '${{FEEDBACK_BEARER}}'\n",
            proxy.port
        ),
    )?;

    let failed = env
        .instrukt(env.home())
        .env("SSL_CERT_FILE", pki.ca_cert_path())
        .args(["feedback", "--text", note])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&failed.get_output().stderr);
    let stdout = String::from_utf8_lossy(&failed.get_output().stdout);
    for needle in [bearer, note, query_marker] {
        assert!(
            !stderr.contains(needle) && !stdout.contains(needle),
            "output leaked `{needle}`: stdout={stdout:?} stderr={stderr:?}"
        );
    }

    // Governed activity records the action with subject=None (never --text, URL, or bearer).
    let snap = ActivityStore::read_all(&home)?;
    let row = snap
        .governed_actions
        .iter()
        .find(|row| row.action == GovernedAction::Feedback)
        .ok_or_else(|| anyhow::anyhow!("governed action row for feedback"))?;
    assert_eq!(row.subject, None);
    assert_eq!(row.outcome, ActionOutcome::Failed);

    // Check log files under home (if any were written) omit bearer, note, and query marker.
    for entry in walkdir::WalkDir::new(env.home())
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file()
            && entry.path() != home.secrets_file()
            && entry.path() != home.global_config()
            && let Ok(text) = std::fs::read_to_string(entry.path())
        {
            for needle in [bearer, note, query_marker] {
                assert!(
                    !text.contains(needle),
                    "file {} leaked `{needle}`",
                    entry.path().display()
                );
            }
        }
    }
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/product-feedback UC-PF1
// Trust boundary: `reqwest` uses `rustls-platform-verifier`, which honors
// `SSL_CERT_FILE` on Linux for loopback test PKIs (`TlsTestPki`) and defers
// exclusively to Apple Security.framework on macOS without a production override.
#[cfg(target_os = "linux")]
#[test]
fn submits_only_the_admitted_observation() -> anyhow::Result<()> {
    let env = TestEnv::new();
    let stub = FeedbackStub::start(202, vec![], "accepted".into())?;
    let pki = TlsTestPki::new();
    let proxy = pki.trusted_proxy(stub.port, "localhost");
    let bearer = "fb_valid_bearer_token_12345";
    let note = "Generalized workflow observation without identifiers.";

    // 1. Default off exits nonzero with zero network traffic.
    env.run(env.home(), ["config", "init", "--global"])
        .success();
    let disabled = env
        .instrukt(env.home())
        .env("SSL_CERT_FILE", pki.ca_cert_path())
        .args(["feedback", "--text", note])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "disabled",
        String::from_utf8_lossy(&disabled.get_output().stderr)
    );
    assert!(stub.captured().is_empty());

    // 2. Configure trusted HTTPS collector + bearer; blank and oversized notes
    //    are refused before any network request reaches the collector.
    let home = Home::at_user_home(env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "FEEDBACK_BEARER", bearer)?;
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nfeedback:\n  destination: 'https://localhost:{}/hooks/inbound/feedback?v=1'\n  secret: '${{FEEDBACK_BEARER}}'\n",
            proxy.port
        ),
    )?;

    env.instrukt(env.home())
        .env("SSL_CERT_FILE", pki.ca_cert_path())
        .args(["feedback", "--text", "   "])
        .assert()
        .failure();
    let over_limit = "a".repeat(instrukt_runner::feedback::MAX_FEEDBACK_TEXT_BYTES + 1);
    env.instrukt(env.home())
        .env("SSL_CERT_FILE", pki.ca_cert_path())
        .args(["feedback", "--text", &over_limit])
        .assert()
        .failure();
    assert!(
        stub.captured().is_empty(),
        "blank and oversized notes must never reach the collector"
    );

    // 3. Valid observation sends once directly (ignoring ambient proxy vars).
    let run = env
        .instrukt(env.home())
        .env("SSL_CERT_FILE", pki.ca_cert_path())
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("ALL_PROXY", "http://127.0.0.1:1")
        .args(["feedback", "--text", note])
        .assert()
        .success();

    insta::assert_snapshot!(
        "submitted",
        String::from_utf8_lossy(&run.get_output().stdout)
    );

    let captured = stub.captured();
    assert_eq!(captured.len(), 1);
    let post = &captured[0];
    assert_eq!(post.method, "POST");
    assert_eq!(post.url, "/hooks/inbound/feedback?v=1");
    let body_json: serde_json::Value = serde_json::from_slice(&post.body)?;
    assert_eq!(body_json, serde_json::json!({ "text": note }));

    let header = |name: &str| {
        post.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(header("user-agent"), Some("instrukt"));
    assert_eq!(
        header("authorization"),
        Some(format!("Bearer {bearer}").as_str())
    );
    assert_eq!(header("content-type"), Some("application/json"));

    // Outside-call standing records origin-only scope without query/path/secret.
    let status_out = env
        .run(env.home(), ["status", "--json"])
        .success()
        .get_output()
        .stdout
        .clone();
    let status_json: serde_json::Value = serde_json::from_slice(&status_out)?;
    let feedback_entry = status_json["outside_calls"]["services"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing outside_calls.services: {status_json}"))?
        .iter()
        .find(|entry| entry["service"].as_str() == Some("feedback"))
        .ok_or_else(|| anyhow::anyhow!("missing feedback standing entry: {status_json}"))?;
    let expected_origin = format!("https://localhost:{}", proxy.port);
    assert_eq!(
        feedback_entry["scope"].as_str(),
        Some(expected_origin.as_str())
    );
    assert_eq!(feedback_entry["last_hour_charged"].as_u64(), Some(1));
    assert_eq!(feedback_entry["last_hour_uncharged"].as_u64(), Some(0));

    // Governed activity records Feedback with subject=None.
    let snap = ActivityStore::read_all(&home)?;
    let row = snap
        .governed_actions
        .iter()
        .find(|row| {
            row.action == GovernedAction::Feedback && row.outcome == ActionOutcome::Completed
        })
        .ok_or_else(|| anyhow::anyhow!("completed governed action row for feedback"))?;
    assert_eq!(row.subject, None);
    assert_eq!(row.code, None);
    Ok(())
}

// Trust boundary: requires Linux `SSL_CERT_FILE` via `rustls-platform-verifier`.
#[cfg(target_os = "linux")]
#[test]
fn redirect_never_reaches_second_collector() -> anyhow::Result<()> {
    let env = TestEnv::new();
    let second = FeedbackStub::start(202, vec![], "accepted".into())?;
    let pki = TlsTestPki::new();
    let second_proxy = pki.trusted_proxy(second.port, "localhost");
    let first = FeedbackStub::start(
        307,
        vec![(
            "Location".into(),
            format!(
                "https://localhost:{}/hooks/inbound/feedback",
                second_proxy.port
            ),
        )],
        "redirected".into(),
    )?;
    let first_proxy = pki.trusted_proxy(first.port, "localhost");

    std::fs::create_dir_all(env.instrukt_home())?;
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nfeedback:\n  destination: 'https://localhost:{}/hooks/inbound/feedback'\n",
            first_proxy.port
        ),
    )?;

    env.instrukt(env.home())
        .env("SSL_CERT_FILE", pki.ca_cert_path())
        .args(["feedback", "--text", "redirect test note"])
        .assert()
        .failure();

    assert_eq!(first.captured().len(), 1);
    assert!(
        second.captured().is_empty(),
        "redirects must be disabled so second collector receives zero requests"
    );
    Ok(())
}

// Trust boundary: requires Linux `SSL_CERT_FILE` via `rustls-platform-verifier`.
#[cfg(target_os = "linux")]
#[test]
fn lost_response_is_not_replayed() -> anyhow::Result<()> {
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    let env = TestEnv::new();
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    listener.set_nonblocking(true)?;
    let handle = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf);
                    // Drop the connection immediately without writing an HTTP response.
                    drop(stream);
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let pki = TlsTestPki::new();
    let proxy = pki.trusted_proxy(port, "localhost");
    std::fs::create_dir_all(env.instrukt_home())?;
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nfeedback:\n  destination: 'https://localhost:{}/hooks/inbound/feedback'\n",
            proxy.port
        ),
    )?;

    let failed = env
        .instrukt(env.home())
        .env("SSL_CERT_FILE", pki.ca_cert_path())
        .args(["feedback", "--text", "lost response test note"])
        .assert()
        .failure();
    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();

    let stderr = String::from_utf8_lossy(&failed.get_output().stderr);
    let trimmed = stderr.trim_end();
    let open = trimmed
        .find('(')
        .ok_or_else(|| anyhow::anyhow!("expected parenthetical transport detail: {trimmed}"))?;
    let close = trimmed
        .rfind(')')
        .ok_or_else(|| anyhow::anyhow!("expected closing parenthesis in detail: {trimmed}"))?;
    let normalized = format!("{}<detail>{}", &trimmed[..=open], &trimmed[close..]);
    let expected = format!(
        "instrukt: {}",
        instrukt_runner::feedback::FeedbackSendError::UnknownOutcome {
            detail: "<detail>".into(),
        }
    );
    assert_eq!(
        normalized, expected,
        "dropped response must report FeedbackSendError::UnknownOutcome"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "dropped response must never be replayed"
    );
    Ok(())
}

// =========================================================================
// Task 5: Ingress collector convergence & `/hooks/inbound/feedback` (UC-PF2)
// =========================================================================

struct FeedbackIngressFixture {
    env: TestEnv,
    cluster: crate::common::nats::NatsServer,
    _pki: TlsTestPki,
    cluster_proxy: crate::common::nats::LoopbackProxy,
    receiver: crate::fixtures::webhooks::Receiver,
    seed: String,
    ingress_id: &'static str,
    reactions_id: &'static str,
}

impl FeedbackIngressFixture {
    fn start(secret: Option<&str>, with_sign_in_url: bool) -> anyhow::Result<Self> {
        use crate::common::nats::NatsServer;
        let key = nkeys::KeyPair::new_user();
        let seed = key.seed()?;
        let pubkey = key.public_key();
        let cluster = NatsServer::with_authorized_keys(&[&pubkey]);
        let pki = TlsTestPki::new();
        let cluster_proxy = pki.trusted_proxy(cluster.port(), "localhost");

        let mut env = TestEnv::new();
        env.set_env("SSL_CERT_FILE", &pki.ca_cert_path().display().to_string());
        let ingress_id = "1111111111111111";
        let reactions_id = "2222222222222222";
        let state_dir = env.instrukt_home().join("state");
        std::fs::create_dir_all(&state_dir)?;
        std::fs::write(state_dir.join("machine-id"), format!("{ingress_id}\n"))?;
        let home = Home::at_user_home(env.home().to_path_buf());
        instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed)?;
        if let Some(tok) = secret {
            instrukt_core::config::set_secret(&home, "FEEDBACK_INGRESS_SECRET", tok)?;
        }

        // Converge INSTRUKT_FEEDBACK + feedback-curator on the cluster NATS server.
        let nats_client = crate::common::nats::client_with_seed(&cluster.url, &seed);
        instrukt_runner::feedback::converge_feedback_stream(&nats_client)?;

        let secret_line = if secret.is_some() {
            "    secret: '${FEEDBACK_INGRESS_SECRET}'\n"
        } else {
            ""
        };
        let base_yaml = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nnats:\n  cluster: {{url: 'tls://localhost:{}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\nfeedback:\n  receiver:\n    enabled: true\n{secret_line}",
            cluster_proxy.port
        );
        std::fs::write(env.instrukt_home().join("instrukt.yaml"), &base_yaml)?;

        // Reserve a free loopback port and spawn `instrukt webhooks serve`.
        let receiver = if with_sign_in_url {
            crate::fixtures::webhooks::Receiver::start_sign_in_only_ingress(
                &env,
                ingress_id,
                reactions_id,
            )
        } else {
            spawn_feedback_only_receiver(&env, &base_yaml, ingress_id, reactions_id)?
        };

        Ok(Self {
            env,
            cluster,
            _pki: pki,
            cluster_proxy,
            receiver,
            seed,
            ingress_id,
            reactions_id,
        })
    }

    fn write_global(
        &self,
        extra_feedback_yaml: &str,
        with_sign_in_url: bool,
    ) -> anyhow::Result<()> {
        let port = self.receiver.port();
        let url_part = if with_sign_in_url {
            format!(", url: 'http://127.0.0.1:{port}'")
        } else {
            String::new()
        };
        let yaml = format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress: {{computer: '{}', reactions: '{}', port: {port}{url_part}}}\nnats:\n  cluster: {{url: 'tls://localhost:{}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\n{extra_feedback_yaml}",
            self.ingress_id, self.reactions_id, self.cluster_proxy.port
        );
        std::fs::write(self.env.instrukt_home().join("instrukt.yaml"), yaml)?;
        Ok(())
    }

    fn cluster_client(&self) -> instrukt_runner::transport::NatsClient {
        crate::common::nats::client_with_seed(&self.cluster.url, &self.seed)
    }
}

fn spawn_feedback_only_receiver(
    env: &TestEnv,
    base_yaml: &str,
    ingress_id: &str,
    reactions_id: &str,
) -> anyhow::Result<crate::fixtures::webhooks::Receiver> {
    let global = env.instrukt_home().join("instrukt.yaml");
    for _ in 0..10 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let yaml = format!(
            "{base_yaml}ingress: {{computer: '{ingress_id}', reactions: '{reactions_id}', port: {port}}}\n"
        );
        std::fs::write(&global, yaml)?;
        drop(listener);
        match crate::fixtures::webhooks::Receiver::spawn_for_env(env, port) {
            Ok(receiver) => return Ok(receiver),
            Err(detail) if detail.contains("Address already in use") => continue,
            Err(detail) => anyhow::bail!("feedback receiver did not start: {detail}"),
        }
    }
    anyhow::bail!("could not reserve a loopback port after ten bind collisions")
}

fn raw_http_exchange(port: u16, raw_request: &[u8]) -> anyhow::Result<(u16, String)> {
    use std::io::{Read as _, Write as _};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(raw_request)?;
    stream.flush()?;
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    let status = response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| anyhow::anyhow!("missing HTTP status in response: {response:?}"))?;
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    Ok((status, body))
}

fn snapshot_state_entries(
    home: &std::path::Path,
) -> anyhow::Result<Vec<(std::path::PathBuf, u64)>> {
    let state_dir = home.join("state");
    let mut entries = Vec::new();
    if !state_dir.exists() {
        return Ok(entries);
    }
    for entry in walkdir::WalkDir::new(&state_dir) {
        let entry = entry?;
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(&state_dir)?.to_path_buf();
            entries.push((rel, entry.metadata()?.len()));
        }
    }
    entries.sort();
    Ok(entries)
}

// spec: project/instrukt/spec/feature/runner/product-feedback UC-PF2
#[test]
fn accepts_only_valid_feedback_on_ingress() -> anyhow::Result<()> {
    let secret = "ingress_bearer_token_valid_123";
    let fx = FeedbackIngressFixture::start(Some(secret), true)?;
    let screening = ScreeningStub::start()?;
    let state_before = snapshot_state_entries(&fx.env.instrukt_home())?;

    // Wire a reachable screening stub to verify ingress never invokes a model.
    fx.write_global(
        &format!(
            "llm:\n  screening:\n    - url: {}\n      model: qwen2.5-7b-instruct\nfeedback:\n  receiver:\n    enabled: true\n    secret: '${{FEEDBACK_INGRESS_SECRET}}'\n",
            screening.base_url()
        ),
        true,
    )?;

    // 1. Wrong method -> 405 with distinctive feedback body.
    let (status, body) = fx
        .receiver
        .request("PUT", "/hooks/inbound/feedback", b"", &[]);
    assert_eq!(status, 405);
    assert_eq!(
        body,
        instrukt_runner::feedback::FEEDBACK_METHOD_NOT_ALLOWED_BODY
    );

    // 2. Non-exact path -> 404.
    let (status, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback/",
        br#"{"text":"trail"}"#,
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {secret}")),
        ],
    );
    assert_eq!(status, 404);

    // 3. Bad bearer secret -> 401.
    let (status, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"wrong auth"}"#,
        &[
            ("Content-Type", "application/json"),
            ("Authorization", "Bearer wrong_token"),
        ],
    );
    assert_eq!(status, 401);

    // 4. Oversize body (> MAX_FEEDBACK_WIRE_BYTES) -> 413.
    let big = format!(
        "{{\"text\":\"{}\"}}",
        "x".repeat(instrukt_runner::feedback::MAX_FEEDBACK_WIRE_BYTES + 128)
    );
    let (status, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        big.as_bytes(),
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {secret}")),
        ],
    );
    assert_eq!(status, 413);

    // 5. Invalid payload -> 400 (detailed envelope rules are bound in owner unit tests).
    let (status, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"   "}"#,
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {secret}")),
        ],
    );
    assert_eq!(status, 400);

    // 6. Valid POST with extra client identity headers -> 202, and cluster stream
    //    holds ONLY canonical `{"text":"..."}` with zero client headers forwarded,
    //    zero local persistence, zero model calls, and zero domain-event writes.
    let (status, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback?tag=ignored_for_payload",
        br#"  { "text" : "Concise generalized platform gap." }  "#,
        &[
            ("Content-Type", "application/json; charset=utf-8"),
            ("Authorization", &format!("Bearer {secret}")),
            ("X-Forwarded-For", "203.0.113.10"),
            ("X-Tenant-Id", "acme"),
        ],
    );
    assert_eq!(status, 202);

    let cluster = fx.cluster_client();
    let info = cluster
        .stream_info(instrukt_runner::feedback::FEEDBACK_STREAM)?
        .ok_or_else(|| anyhow::anyhow!("INSTRUKT_FEEDBACK stream missing"))?;
    assert_eq!(info.state.messages, 1);

    assert!(
        cluster.stream_info("INSTRUKT_EVENTS")?.is_none(),
        "feedback intake must never write to INSTRUKT_EVENTS"
    );
    assert!(
        screening.requests().is_empty(),
        "feedback ingress must never invoke a model"
    );
    assert_eq!(
        snapshot_state_entries(&fx.env.instrukt_home())?,
        state_before,
        "feedback ingress must persist nothing locally"
    );

    let msg = cluster
        .message(instrukt_runner::feedback::FEEDBACK_STREAM, 1)?
        .ok_or_else(|| anyhow::anyhow!("message 1 missing"))?;
    assert_eq!(
        msg.subject.as_str(),
        instrukt_runner::feedback::FEEDBACK_SUBJECT
    );
    assert_eq!(
        msg.payload.as_ref(),
        br#"{"text":"Concise generalized platform gap."}"#
    );
    for (k, vals) in msg.headers.iter() {
        let name = k.to_string().to_ascii_lowercase();
        assert!(
            name.starts_with("nats-"),
            "unexpected non-NATS header forwarded into stream: {name}={vals:?}"
        );
    }

    // 7. Disabling feedback.receiver takes effect immediately -> 404 without publishing.
    fx.write_global("feedback:\n  receiver:\n    enabled: false\n", true)?;
    let (status, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"after opt-out"}"#,
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {secret}")),
        ],
    );
    assert_eq!(status, 404);
    let after_opt_out = cluster
        .stream_info(instrukt_runner::feedback::FEEDBACK_STREAM)?
        .ok_or_else(|| anyhow::anyhow!("INSTRUKT_FEEDBACK stream missing"))?;
    assert_eq!(
        after_opt_out.state.messages, 1,
        "disabled receiver must reject without publishing"
    );
    Ok(())
}

#[test]
fn chunked_body_stops_at_wire_limit() -> anyhow::Result<()> {
    let fx = FeedbackIngressFixture::start(None, false)?;
    let port = fx.receiver.port();
    // Send > 8 KiB via Transfer-Encoding: chunked (no Content-Length header).
    let chunk_data = "z".repeat(4500);
    let raw = format!(
        "POST /hooks/inbound/feedback HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{chunk_data}\r\n{:x}\r\n{chunk_data}\r\n0\r\n\r\n",
        chunk_data.len(),
        chunk_data.len()
    );
    let (status, _) = raw_http_exchange(port, raw.as_bytes())?;
    assert_eq!(status, 413);
    Ok(())
}

#[test]
fn rotation_invalidates_old_bearer() -> anyhow::Result<()> {
    let old = "bearer_v1_old";
    let new = "bearer_v2_rotated";
    let fx = FeedbackIngressFixture::start(Some(old), false)?;

    let (status, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"before rotation"}"#,
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {old}")),
        ],
    );
    assert_eq!(status, 202);

    // Rotate secret on disk without restarting webhooks serve.
    let home = Home::at_user_home(fx.env.home().to_path_buf());
    instrukt_core::config::set_secret(&home, "FEEDBACK_INGRESS_SECRET", new)?;

    let (status_old, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"with old secret"}"#,
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {old}")),
        ],
    );
    assert_eq!(status_old, 401);

    let (status_new, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"with new secret"}"#,
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {new}")),
        ],
    );
    assert_eq!(status_new, 202);
    Ok(())
}

#[test]
fn missing_secret_keeps_signin_available() -> anyhow::Result<()> {
    let fx = FeedbackIngressFixture::start(Some("initial_secret"), true)?;
    // Point feedback.receiver.secret to an unresolved secret reference.
    fx.write_global(
        "feedback:\n  receiver:\n    enabled: true\n    secret: '${MISSING_FEEDBACK_BEARER}'\n",
        true,
    )?;

    // Feedback route fails closed with 503 and no leaked details.
    let (fb_status, fb_body) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"should fail closed"}"#,
        &[("Content-Type", "application/json")],
    );
    assert_eq!(fb_status, 503);
    assert!(!fb_body.contains("MISSING_FEEDBACK_BEARER"));

    // Independent sign-in route stays fully operational (200).
    let (si_status, _) = fx.receiver.request(
        "GET",
        "/hooks/inbound/sign-in/0123456789abcdef0123456789abcdef",
        b"",
        &[],
    );
    assert_eq!(si_status, 200);
    Ok(())
}

#[test]
fn signin_progresses_during_feedback_wait() -> anyhow::Result<()> {
    // Point feedback cluster at a silent TCP listener that signals once it has
    // accepted the feedback receiver's TLS connect and holds it open until
    // sign-in has returned 200 (zero guessed sleeps or timing margins).
    let stall_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let stall_port = stall_listener.local_addr()?.port();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let stall_thread = std::thread::spawn(move || {
        if let Ok((stream, _)) = stall_listener.accept() {
            let _ = entered_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(15));
            drop(stream);
        }
    });

    let fx = FeedbackIngressFixture::start(None, true)?;
    let port = fx.receiver.port();
    let yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress: {{computer: '{}', reactions: '{}', port: {port}, url: 'http://127.0.0.1:{port}'}}\nnats:\n  cluster: {{url: 'tls://127.0.0.1:{stall_port}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\nfeedback:\n  receiver:\n    enabled: true\n",
        fx.ingress_id, fx.reactions_id
    );
    std::fs::write(fx.env.instrukt_home().join("instrukt.yaml"), yaml)?;

    let fb_handle = std::thread::spawn(move || {
        let body = r#"{"text":"stalled"}"#;
        let req = format!(
            "POST /hooks/inbound/feedback HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        raw_http_exchange(port, req.as_bytes())
    });

    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|error| {
            anyhow::anyhow!("feedback request never reached stalled cluster: {error}")
        })?;

    // Sign-in completes while the feedback TLS handshake is still held open.
    let (si_status, _) = fx.receiver.request(
        "GET",
        "/hooks/inbound/sign-in/0123456789abcdef0123456789abcdef",
        b"",
        &[],
    );
    assert_eq!(si_status, 200);

    let _ = release_tx.send(());
    let _ = stall_thread.join();
    let (fb_status, _) = fb_handle
        .join()
        .map_err(|_| anyhow::anyhow!("feedback request thread panicked"))??;
    assert_eq!(fb_status, 503);
    Ok(())
}

#[test]
fn full_stream_preserves_previous_notes() -> anyhow::Result<()> {
    let fx = FeedbackIngressFixture::start(None, false)?;
    for i in 1..=16 {
        let body = format!("{{\"text\":\"observation #{i}\"}}");
        let (status, _) = fx.receiver.request(
            "POST",
            "/hooks/inbound/feedback",
            body.as_bytes(),
            &[("Content-Type", "application/json")],
        );
        assert_eq!(status, 202, "submission #{i} should be accepted");
    }

    // 17th submission hits DiscardNew max_messages=16 -> 503, leaving earlier 16 intact.
    let (status_17, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"observation #17 overflow"}"#,
        &[("Content-Type", "application/json")],
    );
    assert_eq!(status_17, 503);

    let cluster = fx.cluster_client();
    let info = cluster
        .stream_info(instrukt_runner::feedback::FEEDBACK_STREAM)?
        .ok_or_else(|| anyhow::anyhow!("stream missing"))?;
    assert_eq!(info.state.messages, 16);
    assert_eq!(info.state.first_sequence, 1);
    let first = cluster
        .message(instrukt_runner::feedback::FEEDBACK_STREAM, 1)?
        .ok_or_else(|| anyhow::anyhow!("first message missing"))?;
    assert_eq!(first.payload.as_ref(), br#"{"text":"observation #1"}"#);
    Ok(())
}

#[test]
fn cluster_outage_never_uses_local_store() -> anyhow::Result<()> {
    let mut fx = FeedbackIngressFixture::start(None, false)?;
    // Stop the cluster NATS server completely and snapshot the entire home tree.
    fx.cluster.stop();
    let home_root = fx.env.instrukt_home();
    let snapshot_non_log_files = || -> anyhow::Result<Vec<(std::path::PathBuf, u64)>> {
        let mut files = Vec::new();
        for entry in walkdir::WalkDir::new(&home_root) {
            let entry = entry?;
            if entry.file_type().is_file() {
                let rel = entry.path().strip_prefix(&home_root)?.to_path_buf();
                if rel.starts_with("logs") {
                    continue;
                }
                files.push((rel, entry.metadata()?.len()));
            }
        }
        files.sort();
        Ok(files)
    };
    let before = snapshot_non_log_files()?;

    let (status, _) = fx.receiver.request(
        "POST",
        "/hooks/inbound/feedback",
        br#"{"text":"during cluster outage"}"#,
        &[("Content-Type", "application/json")],
    );
    assert_eq!(status, 503);

    // Zero local DB, queue, spool, or state files created or modified on outage.
    assert_eq!(
        snapshot_non_log_files()?,
        before,
        "ingress must never buffer or persist any local file during cluster outage"
    );
    Ok(())
}

#[derive(Clone)]
struct ScreeningReply {
    status: u16,
    body: Vec<u8>,
}

impl ScreeningReply {
    fn benign() -> Self {
        Self::completion(r#"{"verdict":"benign"}"#)
    }

    fn flagged(reason: &str) -> Self {
        let verdict = serde_json::json!({ "verdict": "flagged", "reason": reason }).to_string();
        Self::completion(&verdict)
    }

    fn completion(content: &str) -> Self {
        let payload = serde_json::json!({
            "choices": [{
                "finish_reason": "stop",
                "message": { "content": content }
            }]
        })
        .to_string()
        .into_bytes();
        Self {
            status: 200,
            body: payload,
        }
    }

    fn outage() -> Self {
        Self {
            status: 503,
            body: b"upstream unavailable".to_vec(),
        }
    }
}

type ScreeningResponder = Box<dyn Fn(&str) -> ScreeningReply + Send + Sync>;
type ScreeningGate = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

struct ScreeningStub {
    port: u16,
    responder: Arc<Mutex<ScreeningResponder>>,
    seen: Arc<Mutex<Vec<String>>>,
    gate: Arc<Mutex<Option<ScreeningGate>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ScreeningStub {
    fn start() -> anyhow::Result<Self> {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0")
                .map_err(|error| anyhow::anyhow!("bind screening stub: {error}"))?,
        );
        let port = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| anyhow::anyhow!("screening stub missing IP"))?
            .port();
        let responder: Arc<Mutex<ScreeningResponder>> =
            Arc::new(Mutex::new(Box::new(|_| ScreeningReply::outage())));
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let gate: Arc<Mutex<Option<ScreeningGate>>> = Arc::new(Mutex::new(None));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let responder_bg = Arc::clone(&responder);
        let seen_bg = Arc::clone(&seen);
        let gate_bg = Arc::clone(&gate);
        let stop_bg = Arc::clone(&stop);
        let server_bg = Arc::clone(&server);

        let handle = std::thread::spawn(move || {
            while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                match server_bg.recv_timeout(Duration::from_millis(25)) {
                    Ok(Some(mut req)) => {
                        let mut raw = String::new();
                        let _ = req.as_reader().read_to_string(&mut raw);
                        seen_bg
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(raw.clone());
                        let held = gate_bg
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take();
                        if let Some((arrived_tx, release_rx)) = held {
                            let _ = arrived_tx.send(());
                            let _ = release_rx.recv_timeout(Duration::from_secs(20));
                        }
                        let reply =
                            (responder_bg.lock().unwrap_or_else(PoisonError::into_inner))(&raw);
                        let mut resp = tiny_http::Response::from_data(reply.body)
                            .with_status_code(reply.status);
                        if let Ok(header) =
                            tiny_http::Header::from_bytes("Content-Type", "application/json")
                        {
                            resp = resp.with_header(header);
                        }
                        let _ = req.respond(resp);
                    }
                    Ok(None) => continue,
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            port,
            responder,
            seen,
            gate,
            stop,
            handle: Some(handle),
        })
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn set_responder(&self, f: impl Fn(&str) -> ScreeningReply + Send + Sync + 'static) {
        *self
            .responder
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Box::new(f);
    }

    fn requests(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn hold_next(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *self.gate.lock().unwrap_or_else(PoisonError::into_inner) = Some((arrived_tx, release_rx));
        (arrived_rx, release_tx)
    }
}

impl Drop for ScreeningStub {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct FeedbackCurationFixture {
    env: TestEnv,
    _local_nats: crate::common::nats::NatsServer,
    cluster_nats: crate::common::nats::NatsServer,
    _pki: TlsTestPki,
    _cluster_proxy: crate::common::nats::LoopbackProxy,
    t3: crate::fixtures::t3::FakeT3,
    screening: ScreeningStub,
    notify_log: std::path::PathBuf,
    seed: String,
}

impl FeedbackCurationFixture {
    fn start() -> anyhow::Result<Self> {
        use crate::common::nats::NatsServer;
        let key = nkeys::KeyPair::new_user();
        let seed = key.seed()?;
        let pubkey = key.public_key();
        let local_nats = NatsServer::with_authorized_keys(&[&pubkey]);
        let cluster_nats = NatsServer::with_authorized_keys(&[&pubkey]);
        let pki = TlsTestPki::new();
        let cluster_proxy = pki.trusted_proxy(cluster_nats.port(), "localhost");

        let mut env = TestEnv::new();
        env.set_env("TZ", "UTC");
        env.set_env("SSL_CERT_FILE", &pki.ca_cert_path().display().to_string());
        let t3 = crate::fixtures::t3::FakeT3::create(&env);

        let ingress_id = "1111111111111111";
        let reactions_id = "2222222222222222";
        let state_dir = env.instrukt_home().join("state");
        std::fs::create_dir_all(&state_dir)?;
        std::fs::write(state_dir.join("machine-id"), format!("{reactions_id}\n"))?;
        let home = Home::at_user_home(env.home().to_path_buf());
        let platform_dir = home.platform_dir();
        std::fs::create_dir_all(&platform_dir)?;
        t3.add_project(&platform_dir);
        instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed)?;

        // Converge INSTRUKT_FEEDBACK + feedback-curator on the cluster broker.
        let cluster_client = crate::common::nats::client_with_seed(&cluster_nats.url, &seed);
        instrukt_runner::feedback::converge_feedback_stream(&cluster_client)?;

        // Publish a synthetic delivered general/procedure/feedback-curation into GlobalIndex.
        let docs_repo = crate::fixtures::documented::project(
            &env,
            "general-docs",
            &[(
                "docs/domain/general/procedure/feedback-curation.md",
                crate::fixtures::documented::snippet(
                    "procedure",
                    "Feedback Curation",
                    "Synthesize screened product feedback observations.",
                    "role: feedback-curator\n",
                    &[],
                    "Compose the digest in this thread, then run `instrukt events alert --feedback-digest`.\n",
                ),
            )],
        );
        t3.add_project(docs_repo.path());

        let screening = ScreeningStub::start()?;
        let notify_log = env.path("notify.log");
        let notify_cmd = format!(
            "/bin/sh -c 'printf \"%s|%s\\n\" \"$1\" \"$2\" >> {}' --",
            instrukt_core::process::shell_quote(&notify_log.display().to_string())
        );

        let global_yaml = [
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}"),
            "runner:".into(),
            "  runtime: t3".into(),
            format!("  notify: {notify_cmd:?}"),
            "ingress:".into(),
            format!("  computer: '{ingress_id}'"),
            format!("  reactions: '{reactions_id}'"),
            "  port: 8787".into(),
            "nats:".into(),
            format!("  local: {{url: '{}'}}", local_nats.url),
            format!(
                "  cluster: {{url: 'tls://localhost:{}'}}",
                cluster_proxy.port
            ),
            "  seed: '${INSTRUKT_NATS_SEED}'".into(),
            "llm:".into(),
            "  screening:".into(),
            format!("    - url: {}", screening.base_url()),
            "      model: qwen2.5-7b-instruct".into(),
            "feedback:".into(),
            "  curation:".into(),
            "    enabled: true".into(),
            String::new(),
        ]
        .join("\n");
        std::fs::write(env.instrukt_home().join("instrukt.yaml"), global_yaml)?;
        env.run(env.home(), ["config", "validate", "--global"])
            .success();
        env.run(docs_repo.path(), ["sync"]).success();

        Ok(Self {
            env,
            _local_nats: local_nats,
            cluster_nats,
            _pki: pki,
            _cluster_proxy: cluster_proxy,
            t3,
            screening,
            notify_log,
            seed,
        })
    }

    fn cluster_client(&self) -> instrukt_runner::transport::NatsClient {
        crate::common::nats::client_with_seed(&self.cluster_nats.url, &self.seed)
    }

    fn publish_note(&self, text: &str) -> anyhow::Result<()> {
        let client = self.cluster_client();
        let submission = instrukt_runner::feedback::FeedbackSubmission::new(text)?;
        let payload = submission.to_wire_bytes()?;
        instrukt_outside::runtime::block_on(instrukt_runner::feedback::publish_feedback_within(
            &client,
            payload,
            Duration::from_secs(5),
        ))
        .map_err(|error| anyhow::anyhow!("block_on publish: {error}"))??;
        Ok(())
    }

    fn set_short_ack_wait(&self, ack_wait: Duration) -> anyhow::Result<()> {
        let mut cfg = instrukt_runner::feedback::desired_consumer_config();
        cfg.ack_wait = ack_wait;
        self.cluster_client()
            .ensure_consumer(instrukt_runner::feedback::FEEDBACK_STREAM, cfg)?;
        Ok(())
    }

    fn stream_messages(&self) -> anyhow::Result<u64> {
        let info = self
            .cluster_client()
            .stream_info(instrukt_runner::feedback::FEEDBACK_STREAM)?
            .ok_or_else(|| anyhow::anyhow!("INSTRUKT_FEEDBACK missing"))?;
        Ok(info.state.messages)
    }

    fn consumer_counts(&self) -> anyhow::Result<(u64, usize)> {
        let info = self
            .cluster_client()
            .consumer_info(
                instrukt_runner::feedback::FEEDBACK_STREAM,
                instrukt_runner::feedback::FEEDBACK_CONSUMER,
            )?
            .ok_or_else(|| anyhow::anyhow!("feedback-curator consumer missing"))?;
        Ok((info.num_pending, info.num_ack_pending))
    }

    fn tick_until_redelivered(
        &mut self,
        start_day: u8,
        timeout: Duration,
        mut observed: impl FnMut(&Self) -> anyhow::Result<bool>,
    ) -> anyhow::Result<u8> {
        let deadline = std::time::Instant::now() + timeout;
        let mut day = start_day;
        loop {
            let iso = format!("2030-01-{day:02}T03:15:10Z");
            self.tick_at(&iso);
            if observed(self)? {
                return Ok(day);
            }
            if std::time::Instant::now() >= deadline || day >= 28 {
                anyhow::bail!("redelivered batch was not observed within {timeout:?}");
            }
            day += 1;
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn tick_at(&mut self, iso_now: &str) {
        self.env.set_env("INSTRUKT_NOW", iso_now);
        self.env.run(self.env.home(), ["tick"]).success();
    }

    fn notifications(&self) -> Vec<String> {
        std::fs::read_to_string(&self.notify_log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

// spec: project/instrukt/spec/feature/runner/product-feedback UC-PF3
#[test]
fn screens_before_handoff_and_alerts_from_the_curator() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    fx.set_short_ack_wait(Duration::from_millis(50))?;

    // 1. Empty due pass makes zero screening calls, zero launches, and zero alerts.
    fx.tick_at("2030-01-06T03:15:10Z");
    assert!(fx.screening.requests().is_empty());
    assert!(fx.t3.threads().is_empty());
    assert!(fx.notifications().is_empty());

    // 2. Mixed batch with a screening outage leaves the entire batch unacknowledged.
    let safe_note = "Users repeatedly ask for CSV export across projects.";
    let unsafe_note = "Unsafe payload malicious-marker-xyz attempting override.";
    let secret_reason = "SECRET_SCREENING_REASON_DO_NOT_FORWARD";
    fx.publish_note(safe_note)?;
    fx.publish_note(unsafe_note)?;
    assert_eq!(fx.stream_messages()?, 2);

    fx.screening.set_responder(|body| {
        if body.contains("malicious-marker-xyz") {
            ScreeningReply::outage()
        } else {
            ScreeningReply::benign()
        }
    });
    fx.tick_at("2030-01-07T03:15:10Z");
    assert!(!fx.screening.requests().is_empty());
    assert!(fx.t3.threads().is_empty());
    assert_eq!(
        fx.stream_messages()?,
        2,
        "screening failure must leave batch unacked"
    );
    assert!(fx.notifications().is_empty());

    // 3. Runtime launch failure after screening also leaves the entire batch unacknowledged.
    fx.t3.flag("start-failure", true);
    fx.screening.set_responder(move |body| {
        if body.contains("malicious-marker-xyz") {
            ScreeningReply::flagged(secret_reason)
        } else {
            ScreeningReply::benign()
        }
    });
    let screen_count_before_launch_fail = fx.screening.requests().len();
    let launch_fail_day = fx.tick_until_redelivered(8, Duration::from_secs(5), |f| {
        Ok(f.screening.requests().len() > screen_count_before_launch_fail)
    })?;
    assert!(fx.t3.threads().is_empty());
    assert_eq!(
        fx.stream_messages()?,
        2,
        "launch failure must leave batch unacked"
    );
    assert!(fx.notifications().is_empty());

    // 4. Successful pass screens every item, hands only safe text to the bound curator
    //    in the platform home, excludes unsafe text and screening reason, and
    //    acknowledges all judged items only after verified acceptance.
    fx.t3.flag("start-failure", false);
    let success_day =
        fx.tick_until_redelivered(launch_fail_day + 1, Duration::from_secs(5), |f| {
            Ok(!f.t3.threads().is_empty())
        })?;

    let threads = fx.t3.threads();
    assert_eq!(
        threads.len(),
        1,
        "expected 1 curator thread, got: {threads:?}"
    );
    let curator_id = &threads[0];
    assert_eq!(fx.t3.title(curator_id), "Product feedback digest");
    let home = Home::at_user_home(fx.env.home().to_path_buf());
    assert_eq!(
        std::fs::canonicalize(fx.t3.folder(curator_id))?,
        std::fs::canonicalize(home.platform_dir())?
    );
    let opening_raw = fx.t3.messages(curator_id);
    let opening_items: Vec<serde_json::Value> = serde_json::from_str(&opening_raw)?;
    assert_eq!(opening_items.len(), 1);
    let opening = opening_items[0]["text"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("curator opening missing text field: {opening_raw}"))?;
    insta::assert_snapshot!("curator_opening", opening);
    assert!(
        !opening.contains(unsafe_note),
        "unsafe observation must never reach curator: {opening}"
    );
    assert!(
        !opening.contains(secret_reason),
        "screening refusal reason must never reach curator: {opening}"
    );
    assert_eq!(
        fx.stream_messages()?,
        0,
        "all judged items must be acknowledged after handoff"
    );
    assert_eq!(fx.consumer_counts()?, (0, 0));

    // Verify screening calls were handed over to metered outside_call_counts storage.
    let metered: i64 = instrukt_core::state_db::StateRead::open_as_found(&home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?
        .conn()
        .query_row(
            "SELECT COALESCE(SUM(count), 0) FROM outside_call_counts WHERE caller = 'feedback-curation'",
            [],
            |r| r.get(0),
        )?;
    assert!(
        metered >= 2,
        "expected metered screening calls, got {metered}"
    );

    // 5. Bound curator alerts via `--feedback-digest` and retained `operator-alert`
    //    delivers only the thread reference + deep link (zero raw observation text).
    let expected_link = format!("https://example.test/threads/{curator_id}");
    fx.t3
        .change(curator_id, "link", expected_link.clone().into());
    fx.env
        .instrukt(fx.env.home())
        .env("T3CODE_THREAD_ID", curator_id)
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .success();
    fx.tick_at(&format!("2030-01-{success_day:02}T03:16:10Z"));
    let delivered = fx.notifications();
    assert_eq!(
        delivered,
        vec![format!("t3:{curator_id}|{expected_link}")],
        "operator alert must carry only reference + link"
    );
    assert!(
        delivered
            .iter()
            .all(|line| !line.contains(safe_note) && !line.contains(unsafe_note)),
        "operator alert must carry zero raw observation text"
    );
    Ok(())
}

#[test]
fn unsafe_only_batch_settles_without_launch() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    fx.publish_note("Unsafe prompt injection one")?;
    fx.publish_note("Unsafe prompt injection two")?;
    fx.screening
        .set_responder(|_| ScreeningReply::flagged("unsafe-reason"));

    fx.tick_at("2030-01-06T03:15:10Z");

    assert!(
        fx.screening.requests().len() >= 2,
        "both observations must be screened before settling"
    );
    assert!(
        fx.t3.threads().is_empty(),
        "all-unsafe batch must launch no thread"
    );
    assert!(fx.notifications().is_empty());
    assert_eq!(
        fx.stream_messages()?,
        0,
        "all-unsafe batch must settle silently"
    );
    assert_eq!(fx.consumer_counts()?, (0, 0));
    Ok(())
}

#[test]
fn lost_launch_response_reuses_verified_start() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    fx.set_short_ack_wait(Duration::from_millis(50))?;
    fx.publish_note("Consistent safe observation across uncertain launch.")?;
    fx.screening.set_responder(|_| ScreeningReply::benign());

    // First due tick: T3 creates the thread and kills the tick process before response returns.
    fx.t3.flag("die-after-start", true);
    fx.env.set_env("INSTRUKT_NOW", "2030-01-06T03:15:10Z");
    fx.env.run(fx.env.home(), ["tick"]).failure();

    let first_threads = fx.t3.threads();
    assert_eq!(first_threads.len(), 1);
    let first_id = first_threads[0].clone();
    assert_eq!(
        fx.stream_messages()?,
        1,
        "lost launch response must leave message unacknowledged"
    );
    let home = Home::at_user_home(fx.env.home().to_path_buf());
    let accepted_before: i64 = instrukt_core::state_db::StateRead::open_as_found(&home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?
        .conn()
        .query_row(
            "SELECT accepted FROM runtime_bindings WHERE kind = 'feedback'",
            [],
            |r| r.get(0),
        )?;
    assert_eq!(accepted_before, 0);

    // Next due tick after broker redelivery reuses the exact same verified start
    // without creating a duplicate thread, marks it accepted, and acknowledges.
    fx.tick_until_redelivered(7, Duration::from_secs(5), |f| Ok(f.stream_messages()? == 0))?;

    assert_eq!(
        fx.t3.threads(),
        vec![first_id],
        "recovery must reuse the exact same thread without creating a duplicate"
    );
    let accepted_after: i64 = instrukt_core::state_db::StateRead::open_as_found(&home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?
        .conn()
        .query_row(
            "SELECT accepted FROM runtime_bindings WHERE kind = 'feedback'",
            [],
            |r| r.get(0),
        )?;
    assert_eq!(accepted_after, 1);
    assert_eq!(fx.stream_messages()?, 0);
    Ok(())
}

#[test]
fn running_service_keeps_waking_during_screening() -> anyhow::Result<()> {
    let fx = FeedbackCurationFixture::start()?;
    fx.publish_note("Slow screening observation while runner service stays alive.")?;

    let clock_file = fx.env.path("clock.txt");
    std::fs::write(&clock_file, "2030-01-06T03:15:10Z\n")?;
    let (arrived_rx, release_tx) = fx.screening.hold_next();
    fx.screening.set_responder(|_| ScreeningReply::benign());

    let child = fx
        .env
        .instrukt_process(fx.env.home())
        .env("INSTRUKT_NOW", format!("@{}", clock_file.display()))
        .arg("run")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;

    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _guard = KillOnDrop(child);

    // Wait until the background curation worker reaches the screening stub.
    arrived_rx
        .recv_timeout(Duration::from_secs(15))
        .map_err(|_| anyhow::anyhow!("background curation worker did not reach screening stub"))?;

    // Advance the service clock by 2 minutes while screening is still held and
    // verify `instrukt run` records a new wake without blocking behind screening.
    std::fs::write(&clock_file, "2030-01-06T03:17:10Z\n")?;
    let home = Home::at_user_home(fx.env.home().to_path_buf());
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let mut advanced = false;
    while std::time::Instant::now() < deadline {
        if let Ok(Some(db)) = instrukt_core::state_db::StateRead::open_as_found(&home)
            && let Ok(last) = db
                .conn()
                .query_row("SELECT last_at FROM wakeups", [], |r| r.get::<_, String>(0))
            && last.as_str() >= "2030-01-06T03:17:10Z"
        {
            advanced = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        advanced,
        "runner service must keep waking while feedback screening waits"
    );

    // Release screening and confirm the curation pass finishes cleanly.
    let _ = release_tx.send(());
    let finish_deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < finish_deadline {
        if fx.stream_messages()? == 0 && fx.t3.threads().len() == 1 {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!(
        "curation pass did not finish after screening resumed (messages={}, threads={:?})",
        fx.stream_messages()?,
        fx.t3.threads()
    )
}

// =========================================================================
// Task 8: Retire only provably obsolete local feedback starts
// =========================================================================

fn seed_settled_curator_start(
    fx: &mut FeedbackCurationFixture,
    note: &str,
    due_at: &str,
    settle_at: &str,
) -> anyhow::Result<(String, String, String)> {
    fx.screening.set_responder(|_| ScreeningReply::benign());
    let before: std::collections::BTreeSet<String> = fx.t3.threads().into_iter().collect();
    fx.publish_note(note)?;
    fx.tick_at(due_at);
    let id = fx
        .t3
        .threads()
        .into_iter()
        .find(|t| !before.contains(t))
        .ok_or_else(|| anyhow::anyhow!("expected new curator thread"))?;
    fx.t3.consume(&id);
    fx.tick_at(settle_at);
    let home = Home::at_user_home(fx.env.home().to_path_buf());
    let key: String = instrukt_core::state_db::StateRead::open_as_found(&home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?
        .conn()
        .query_row(
            "SELECT semantic_key FROM runtime_bindings WHERE kind='feedback' AND session=?1",
            [format!("t3:{id}")],
            |r| r.get(0),
        )?;
    let acquired: String = instrukt_core::state_db::StateRead::open_as_found(&home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?
        .conn()
        .query_row(
            "SELECT acquired_at FROM runtime_key_locks WHERE runtime='t3' AND semantic_key=?1",
            [&key],
            |r| r.get(0),
        )?;
    Ok((id, key, acquired))
}

fn feedback_binding_count(home: &Home, key: &str) -> anyhow::Result<i64> {
    Ok(instrukt_core::state_db::StateRead::open_as_found(home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM runtime_bindings WHERE kind='feedback' AND semantic_key=?1",
            [key],
            |r| r.get(0),
        )?)
}

#[test]
fn feedback_start_survives_archive_past_max_age_without_refreshing_lock() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    let (id, key, acquired) = seed_settled_curator_start(
        &mut fx,
        "Observation for archived-thread preservation.",
        "2030-01-06T03:15:10Z",
        "2030-01-06T03:16:10Z",
    )?;
    let home = Home::at_user_home(fx.env.home().to_path_buf());

    fx.t3.archive(&id);
    fx.tick_at("2030-01-14T04:00:00Z");

    assert_eq!(
        feedback_binding_count(&home, &key)?,
        1,
        "archived curator binding must survive past MaxAge"
    );
    let acquired_after: String = instrukt_core::state_db::StateRead::open_as_found(&home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?
        .conn()
        .query_row(
            "SELECT acquired_at FROM runtime_key_locks WHERE runtime='t3' AND semantic_key=?1",
            [&key],
            |r| r.get(0),
        )?;
    assert_eq!(
        acquired_after, acquired,
        "maintenance sweeps must not refresh acquired_at"
    );
    Ok(())
}

#[test]
fn feedback_start_survives_unavailable_runtime() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    let (id, key, _) = seed_settled_curator_start(
        &mut fx,
        "Observation for unavailable-runtime preservation.",
        "2030-01-06T03:15:10Z",
        "2030-01-06T03:16:10Z",
    )?;
    let home = Home::at_user_home(fx.env.home().to_path_buf());

    fx.t3.delete(&id);
    fx.t3.flag("down", true);
    fx.tick_at("2030-01-14T05:00:00Z");

    assert_eq!(
        feedback_binding_count(&home, &key)?,
        1,
        "binding must survive when runtime observation fails"
    );
    Ok(())
}

#[test]
fn feedback_start_survives_unresolved_input() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    let (id, key, _) = seed_settled_curator_start(
        &mut fx,
        "Observation for unresolved-input preservation.",
        "2030-01-06T03:15:10Z",
        "2030-01-06T03:16:10Z",
    )?;
    let home = Home::at_user_home(fx.env.home().to_path_buf());

    fx.t3.delete(&id);
    {
        let db = instrukt_core::state_db::StateDb::open(&home)?;
        db.conn().execute(
            "INSERT INTO runtime_inputs(runtime,session,input_id,intent,content,state,kind,arrived_at,waiting)
             VALUES('t3',?1,'event:unresolved-1','asap','pending check','unconfirmed','event','2030-01-06T03:16:00Z',0)",
            [&id],
        )?;
    }
    fx.tick_at("2030-01-14T06:00:00Z");

    assert_eq!(
        feedback_binding_count(&home, &key)?,
        1,
        "binding with unresolved input must survive"
    );
    Ok(())
}

#[test]
fn feedback_start_survives_before_max_age() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    let (id, key, _) = seed_settled_curator_start(
        &mut fx,
        "Observation for young-start preservation.",
        "2030-01-15T03:15:10Z",
        "2030-01-15T03:16:10Z",
    )?;
    let home = Home::at_user_home(fx.env.home().to_path_buf());

    fx.t3.delete(&id);
    // 6 days later (< 7d MaxAge): must survive.
    fx.tick_at("2030-01-21T03:15:00Z");

    assert_eq!(
        feedback_binding_count(&home, &key)?,
        1,
        "start younger than MaxAge must survive"
    );
    Ok(())
}

#[test]
fn obsolete_feedback_start_retires_after_opt_out_past_deferred_first_key() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    fx.screening.set_responder(|_| ScreeningReply::benign());

    // Create two distinct accepted feedback curator starts on consecutive nights.
    fx.publish_note("Observation alpha for retirement ordering.")?;
    fx.tick_at("2030-01-06T03:15:10Z");
    let first_created = fx
        .t3
        .threads()
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("first thread missing"))?;
    fx.t3.consume(&first_created);
    fx.tick_at("2030-01-06T03:16:10Z");

    fx.publish_note("Observation beta for retirement ordering.")?;
    fx.tick_at("2030-01-07T03:15:10Z");
    let second_created = fx
        .t3
        .threads()
        .into_iter()
        .find(|id| id != &first_created)
        .ok_or_else(|| anyhow::anyhow!("second thread missing"))?;
    fx.t3.consume(&second_created);
    fx.tick_at("2030-01-07T03:16:10Z");

    let home = Home::at_user_home(fx.env.home().to_path_buf());
    // Order the two feedback bindings by semantic_key: keep the lexicographically first key
    // LIVE (deferred) and delete the lexicographically second key (eligible once >= 7d old).
    let mut pairs: Vec<(String, String)> = {
        let db = instrukt_core::state_db::StateRead::open_as_found(&home)?
            .ok_or_else(|| anyhow::anyhow!("state db missing"))?;
        let mut stmt = db.conn().prepare(
            "SELECT semantic_key, session FROM runtime_bindings WHERE kind='feedback' ORDER BY semantic_key",
        )?;
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
    };
    assert_eq!(pairs.len(), 2);
    let (deferred_key, deferred_session) = pairs.remove(0);
    let (eligible_key, eligible_session) = pairs.remove(0);
    let eligible_native = eligible_session
        .strip_prefix("t3:")
        .ok_or_else(|| anyhow::anyhow!("expected t3 session"))?
        .to_owned();
    let deferred_native = deferred_session
        .strip_prefix("t3:")
        .ok_or_else(|| anyhow::anyhow!("expected t3 session"))?
        .to_owned();

    // Seed an unrelated non-feedback binding to confirm maintenance preserves it.
    {
        let db = instrukt_core::state_db::StateDb::open(&home)?;
        db.conn().execute(
            "INSERT INTO runtime_bindings(runtime,semantic_key,kind,project,subject,session,display_title,checkout,accepted,generation)
             VALUES('t3','instrukt:standing:unrelated@platform','standing',NULL,'instrukt:standing:unrelated@platform','t3:unrelated-1','Standing',?1,1,1)",
            [home.platform_dir().to_string_lossy()],
        )?;
    }

    // Delete ONLY the later eligible thread, then opt out of feedback curation.
    fx.t3.delete(&eligible_native);
    let cfg_path = fx.env.instrukt_home().join("instrukt.yaml");
    let cfg_text = std::fs::read_to_string(&cfg_path)?.replace("enabled: true", "enabled: false");
    std::fs::write(&cfg_path, cfg_text)?;

    // Sweep after >= 7 days: maintenance still runs after opt-out while runtime is available.
    fx.tick_at("2030-01-16T04:00:00Z");

    let db = instrukt_core::state_db::StateRead::open_as_found(&home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?;
    let deferred_left: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM runtime_bindings WHERE kind='feedback' AND semantic_key=?1",
        [&deferred_key],
        |r| r.get(0),
    )?;
    assert_eq!(deferred_left, 1, "deferred live first key must survive");

    let eligible_left: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM runtime_bindings WHERE kind='feedback' AND semantic_key=?1",
        [&eligible_key],
        |r| r.get(0),
    )?;
    assert_eq!(eligible_left, 0, "later eligible absent key must retire");

    let receipt_left: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM runtime_inputs WHERE runtime='t3' AND session=?1",
        [&eligible_native],
        |r| r.get(0),
    )?;
    assert_eq!(
        receipt_left, 0,
        "settled assignment receipt (content & selected_content) must be deleted"
    );

    let lock_left: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM runtime_key_locks WHERE runtime='t3' AND semantic_key=?1",
        [&eligible_key],
        |r| r.get(0),
    )?;
    assert_eq!(lock_left, 0, "retired feedback lock row must be removed");

    let generations: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM runtime_generations WHERE semantic_key=?1",
        [&eligible_key],
        |r| r.get(0),
    )?;
    assert_eq!(
        generations, 0,
        "obsolete feedback retirement must never copy to runtime_generations"
    );

    let unrelated_left: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM runtime_bindings WHERE semantic_key='instrukt:standing:unrelated@platform'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        unrelated_left, 1,
        "unrelated session binding must be preserved"
    );
    assert_eq!(
        fx.t3.threads(),
        vec![deferred_native],
        "live deferred thread must remain untouched in runtime"
    );
    Ok(())
}

#[test]
fn tick_retirement_reaches_eligible_key_past_full_preserved_page() -> anyhow::Result<()> {
    let mut fx = FeedbackCurationFixture::start()?;
    let home = Home::at_user_home(fx.env.home().to_path_buf());

    // Seed enough settled curator starts to exceed RETIREMENT_PAGE_LIMIT.
    for day in 1u8..=10 {
        let note = format!("Observation for multi-page retirement slot {day:02}.");
        let due_at = format!("2030-01-{day:02}T03:15:10Z");
        let settle_at = format!("2030-01-{day:02}T03:16:10Z");
        seed_settled_curator_start(&mut fx, &note, &due_at, &settle_at)?;
    }

    let pairs: Vec<(String, String)> = {
        let db = instrukt_core::state_db::StateRead::open_as_found(&home)?
            .ok_or_else(|| anyhow::anyhow!("state db missing"))?;
        let mut stmt = db.conn().prepare(
            "SELECT semantic_key, session FROM runtime_bindings WHERE kind='feedback' ORDER BY semantic_key",
        )?;
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
    };
    assert_eq!(pairs.len(), 10);

    // Archive the lexicographically first 9 bindings (>1 full page) and delete
    // only the 10th so a fixed-zero page would permanently starve it.
    for (_, session) in &pairs[..9] {
        let native = session
            .strip_prefix("t3:")
            .ok_or_else(|| anyhow::anyhow!("expected t3 session"))?;
        fx.t3.archive(native);
    }
    let (eligible_key, eligible_session) = &pairs[9];
    let eligible_native = eligible_session
        .strip_prefix("t3:")
        .ok_or_else(|| anyhow::anyhow!("expected t3 session"))?;
    fx.t3.delete(eligible_native);

    let cfg_path = fx.env.instrukt_home().join("instrukt.yaml");
    let cfg_text = std::fs::read_to_string(&cfg_path)?.replace("enabled: true", "enabled: false");
    std::fs::write(&cfg_path, cfg_text)?;

    // Run one-shot `instrukt tick` sweeps past FEEDBACK_MAX_AGE, spaced past
    // DEFAULT_SWEEP so every tick executes a real sweep and time-hashed digest
    // seeking reaches past the leading preserved page.
    let mut retired = false;
    for hour in 0u8..24 {
        fx.tick_at(&format!("2030-01-20T{hour:02}:00:00Z"));
        if feedback_binding_count(&home, eligible_key)? == 0 {
            retired = true;
            break;
        }
    }
    assert!(
        retired,
        "one-shot `instrukt tick` must retire eligible key {eligible_key} past >1 full page of preserved bindings"
    );
    let remaining: i64 = instrukt_core::state_db::StateRead::open_as_found(&home)?
        .ok_or_else(|| anyhow::anyhow!("state db missing"))?
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM runtime_bindings WHERE kind='feedback'",
            [],
            |r| r.get(0),
        )?;
    assert_eq!(remaining, 9, "all 9 archived bindings must survive");
    Ok(())
}
