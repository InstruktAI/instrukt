//! Product feedback configuration, sender, ingress, nightly curation, and local
//! binding lifecycle integration checks
//! (`project/instrukt/spec/feature/runner/product-feedback`).

use std::sync::{
    Arc, Mutex,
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
