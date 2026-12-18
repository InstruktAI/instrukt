//! Golden pre-change `state/self-update.json` v1 compatibility test (`TQ-11`).
//! Verifies that a schema-version-1 file written before `failed_local_build`
//! existed decodes cleanly through production `read_state`, preserves every
//! validator, history, hold, and convergence fact, and round-trips cleanly.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use instrukt_core::config::{Configuration, Env, GLOBAL_SCHEMA_VERSION, ReleaseChannel};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::interfaces::UpdateAssessment;
use instrukt_runner::self_update::{
    ConvergenceStage, FailedLocalBuild, LocalFailureCause, PassContext, PollAction,
    STATE_SCHEMA_VERSION, SelfUpdateState, Sha1Commit, host_target_triple, poll_channel,
    read_state, write_state,
};
use jiff::{SignedDuration, Timestamp};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Verbatim version-1 document produced prior to `self-update-from-checkout`
/// (absent `failed_local_build`).
const GOLDEN_PRE_CHANGE_V1_STATE: &str = r#"{
  "schema_version": 1,
  "etag": "\"etag-edge-abc123\"",
  "etag_channel": "edge",
  "etag_api_url": "https://api.github.com",
  "next_poll_at": "2030-01-01T12:05:00Z",
  "last_checked_at": "2030-01-01T12:00:00Z",
  "last_attempt_at": "2030-01-01T11:55:00Z",
  "last_success_at": "2030-01-01T11:56:00Z",
  "last_assessed_at": "2030-01-01T11:56:10Z",
  "assessed_release": "0.1.0+edge.aaaaaaaaaaaa",
  "applied_edge_identities": [
    "0.1.0+edge.999999999999",
    "0.1.0+edge.aaaaaaaaaaaa"
  ],
  "last_applied_asset_updated_at": "2030-01-01T11:50:00Z",
  "held_release": null,
  "held_event_emitted_for": null,
  "notified_held_release": null,
  "notified_failure_episode": null,
  "last_outcome": "ok",
  "assessment": "healthy",
  "failure_stage": null,
  "last_error": null,
  "pending_convergence": {
    "target_release": "0.1.0+edge.bbbbbbbbbbbb",
    "installed_at": "2030-01-01T12:00:00Z",
    "stage": "assess"
  }
}
"#;

#[test]
fn golden_pre_change_v1_state_normalizes_and_round_trips_without_losing_facts() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-v1-"))?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    fsx::write(home.self_update_state_file(), GOLDEN_PRE_CHANGE_V1_STATE)?;

    let loaded = read_state(&home)?.ok_or("expected golden v1 self-update state to decode")?;
    assert_eq!(loaded.schema_version, STATE_SCHEMA_VERSION);
    assert_eq!(loaded.etag.as_deref(), Some("\"etag-edge-abc123\""));
    assert_eq!(loaded.etag_channel, Some(ReleaseChannel::Edge));
    assert_eq!(
        loaded.etag_api_url.as_deref(),
        Some("https://api.github.com")
    );
    assert_eq!(
        loaded.applied_edge_identities,
        vec![
            "0.1.0+edge.999999999999".to_owned(),
            "0.1.0+edge.aaaaaaaaaaaa".to_owned()
        ]
    );
    assert_eq!(
        loaded.last_applied_asset_updated_at.as_deref(),
        Some("2030-01-01T11:50:00Z")
    );
    assert_eq!(loaded.assessment, Some(UpdateAssessment::Healthy));
    let pending = loaded
        .pending_convergence
        .as_ref()
        .ok_or("pending_convergence must survive v1 decode")?;
    assert_eq!(pending.target_release, "0.1.0+edge.bbbbbbbbbbbb");
    assert_eq!(pending.stage, ConvergenceStage::Assess);
    assert_eq!(loaded.failed_local_build, None);

    // Round-trip through current writer preserves every field and adds failed_local_build cleanly.
    let mut updated = loaded.clone();
    updated.failed_local_build = Some(FailedLocalBuild {
        commit: Sha1Commit::parse(&"c".repeat(40))?,
        cause: LocalFailureCause::Disk {
            required_free_bytes: std::num::NonZeroU64::new(25 * 1024 * 1024 * 1024)
                .ok_or("non-zero disk budget")?,
        },
    });
    write_state(&home, &updated)?;
    let reloaded = read_state(&home)?.ok_or("expected round-tripped state to decode")?;
    assert_eq!(reloaded, updated);
    Ok(())
}

#[test]
fn read_state_rejects_failed_local_build_with_short_sha() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-bad-sha-"))?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    fsx::write(
        home.self_update_state_file(),
        r#"{"schema_version":1,"failed_local_build":{"commit":"short","cause":{"kind":"test"}}}"#,
    )?;
    assert!(read_state(&home).is_err());
    Ok(())
}

#[test]
fn read_state_rejects_failed_local_build_with_zero_disk_budget() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-zero-disk-"))?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    fsx::write(
        home.self_update_state_file(),
        format!(
            r#"{{"schema_version":1,"failed_local_build":{{"commit":"{}","cause":{{"kind":"disk","required_free_bytes":0}}}}}}"#,
            "d".repeat(40)
        ),
    )?;
    assert!(read_state(&home).is_err());
    Ok(())
}

#[test]
fn systemd_transient_adapter_records_allowlist_and_unsets_absent_install_dir() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use instrukt_runner::install::{
        SystemdTransientLaunch, launch_systemd_transient, maintenance_environment,
    };
    use instrukt_runner::runner::{LaunchOutcome, WorkerIdentity};

    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("systemd-transient-ok-"))?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let fake_bin = dir.path().join("bin");
    fsx::create_dir_all(&fake_bin)?;
    let record_log = dir.path().join("systemd-run.args");
    let exe = dir.path().join("instrukt");
    let stub = fake_bin.join("systemd-run");
    fsx::write(
        &stub,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\nexit 0\n",
            record_log.display()
        ),
    )?;
    fsx::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))?;

    let env = instrukt_core::config::Env::from_pairs([(
        "INSTRUKT_WRITE_FENCE",
        "/tmp/fence:record=/tmp/f",
    )]);
    let path_str = fake_bin.to_string_lossy().into_owned();
    let maint_env = maintenance_environment(&home, &env, &exe, &path_str)?;
    let outcome = launch_systemd_transient(&SystemdTransientLaunch {
        home: &home,
        executable: &exe,
        work_dir: dir.path(),
        path_env: &path_str,
        maint_env: &maint_env,
        budget: Duration::from_secs(5),
    });
    assert!(matches!(
        outcome,
        LaunchOutcome::Started(WorkerIdentity::TransientUnit(_))
    ));
    let args: Vec<String> = std::fs::read_to_string(&record_log)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(args.iter().any(|a| a == "--user"));
    assert!(args.iter().any(|a| a == "--service-type=exec"));
    assert!(args.iter().any(|a| a == "--collect"));
    assert!(
        args.iter()
            .any(|a| a == "--property=UnsetEnvironment=INSTRUKT_INSTALL_DIR"),
        "absent INSTRUKT_INSTALL_DIR must be explicitly unset: {args:?}"
    );
    assert!(
        args.iter()
            .any(|a| a == "--setenv=INSTRUKT_WRITE_FENCE=/tmp/fence:record=/tmp/f")
    );
    assert_eq!(args.last().map(String::as_str), Some("--self-update"));
    Ok(())
}

#[test]
fn systemd_transient_adapter_reports_non_zero_exit_as_definite_refusal() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use instrukt_runner::install::{
        SystemdTransientLaunch, launch_systemd_transient, maintenance_environment,
    };
    use instrukt_runner::runner::LaunchOutcome;

    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("systemd-transient-refused-"))?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let fake_bin = dir.path().join("bin");
    fsx::create_dir_all(&fake_bin)?;
    let exe = dir.path().join("instrukt");
    let stub = fake_bin.join("systemd-run");
    fsx::write(&stub, "#!/bin/sh\necho 'unit refused' >&2\nexit 1\n")?;
    fsx::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))?;

    let env = instrukt_core::config::Env::default();
    let path_str = fake_bin.to_string_lossy().into_owned();
    let maint_env = maintenance_environment(&home, &env, &exe, &path_str)?;
    let refused = launch_systemd_transient(&SystemdTransientLaunch {
        home: &home,
        executable: &exe,
        work_dir: dir.path(),
        path_env: &path_str,
        maint_env: &maint_env,
        budget: Duration::from_secs(5),
    });
    assert!(matches!(refused, LaunchOutcome::Refused(_)));
    Ok(())
}

#[test]
fn systemd_transient_adapter_reports_startup_timeout_as_uncertain() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use instrukt_runner::install::{
        SystemdTransientLaunch, launch_systemd_transient, maintenance_environment,
    };
    use instrukt_runner::runner::LaunchOutcome;

    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("systemd-transient-timeout-"))?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let fake_bin = dir.path().join("bin");
    fsx::create_dir_all(&fake_bin)?;
    let exe = dir.path().join("instrukt");
    let stub = fake_bin.join("systemd-run");
    fsx::write(&stub, "#!/bin/sh\nsleep 10\n")?;
    fsx::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))?;

    let env = instrukt_core::config::Env::default();
    let path_str = fake_bin.to_string_lossy().into_owned();
    let maint_env = maintenance_environment(&home, &env, &exe, &path_str)?;
    let uncertain = launch_systemd_transient(&SystemdTransientLaunch {
        home: &home,
        executable: &exe,
        work_dir: dir.path(),
        path_env: &path_str,
        maint_env: &maint_env,
        budget: Duration::from_millis(120),
    });
    assert!(matches!(uncertain, LaunchOutcome::Uncertain(_)));
    Ok(())
}

fn respond_http(
    stream: &mut std::net::TcpStream,
    status: &str,
    extra_headers: &str,
    body: &str,
) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes())
}

fn edge_release_payload(base: &str, sums_path: &str, sha12: &str, target: &str) -> String {
    serde_json::json!({
        "tag_name": "edge",
        "draft": false,
        "prerelease": true,
        "assets": [
            {
                "name": "SHA256SUMS",
                "browser_download_url": format!("{base}{sums_path}"),
                "updated_at": "2030-01-01T10:00:00Z"
            },
            {
                "name": format!("instrukt-v0.1.0-edge.{sha12}-{target}.tar.gz"),
                "browser_download_url": format!("{base}/dl/{sha12}.tar.gz")
            }
        ]
    })
    .to_string()
}

fn setup_edge_poll_home(base: &str) -> TestResult<(tempfile::TempDir, Home, Configuration, Env)> {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("self-update-poll-"))?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    let yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: edge\ngithub:\n  api_url: {base}\n"
    );
    fsx::atomic_write(&home.global_config(), yaml.as_bytes())?;
    let config = Configuration::load_global(&home)?;
    let env = Env::from_pairs(std::iter::empty::<(&str, &str)>());
    Ok((dir, home, config, env))
}

#[test]
fn local_edge_poll_rejects_older_caches_etag_then_rejoins_at_equality_with_newer_main() -> TestResult
{
    let target = host_target_triple()?;
    let sha_a = "1".repeat(40);
    let sha_b = "2".repeat(40);
    let sha_c = "3".repeat(40);
    let sum = "a".repeat(64);
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let base = format!("http://{addr}");

    let base_bg = base.clone();
    let sha_a_bg = sha_a.clone();
    let sha_b_bg = sha_b.clone();
    let sha_c_bg = sha_c.clone();
    let server = std::thread::spawn(move || {
        let mut phase = 0usize;
        // Phase 1: release(edge.A) + SHA256SUMS + ref/tags/edge(A) + ref/heads/main(B) + compare(A..B=ahead) + compare(B..A=behind) = 6 reqs
        // Phase 2: conditional 304 on edge.A = 1 req (0 ancestry calls)
        // Phase 3: release(edge.B) + SHA256SUMS + ref/tags/edge(B) + ref/heads/main(C) + compare(B..C=ahead) [active==B elides 2nd compare] = 5 reqs
        for _ in 0..12 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("");
            let has_etag_a = req
                .lines()
                .any(|l| l.to_ascii_lowercase().contains("if-none-match: \"etag-a\""));

            if path == "/repos/InstruktAI/instrukt/releases/tags/edge" {
                phase += 1;
                if phase == 1 {
                    let body =
                        edge_release_payload(&base_bg, "/dl/sums-a", &sha_a_bg[..12], target);
                    respond_http(&mut s, "200 OK", "ETag: \"etag-a\"\r\n", &body).unwrap();
                } else if phase == 2 {
                    assert!(
                        has_etag_a,
                        "expected conditional If-None-Match on settled older edge"
                    );
                    respond_http(&mut s, "304 Not Modified", "", "").unwrap();
                } else {
                    let body =
                        edge_release_payload(&base_bg, "/dl/sums-b", &sha_b_bg[..12], target);
                    respond_http(&mut s, "200 OK", "ETag: \"etag-b\"\r\n", &body).unwrap();
                }
            } else if path == "/dl/sums-a" {
                let text = format!(
                    "{sum}  instrukt-v0.1.0-edge.{}-{target}.tar.gz\n",
                    &sha_a_bg[..12]
                );
                respond_http(&mut s, "200 OK", "", &text).unwrap();
            } else if path == "/dl/sums-b" {
                let text = format!(
                    "{sum}  instrukt-v0.1.0-edge.{}-{target}.tar.gz\n",
                    &sha_b_bg[..12]
                );
                respond_http(&mut s, "200 OK", "", &text).unwrap();
            } else if path == "/repos/InstruktAI/instrukt/git/ref/tags/edge" {
                let sha = if phase == 1 { &sha_a_bg } else { &sha_b_bg };
                let body = serde_json::json!({"object":{"sha": sha, "type": "commit"}}).to_string();
                respond_http(&mut s, "200 OK", "", &body).unwrap();
            } else if path == "/repos/InstruktAI/instrukt/git/ref/heads/main" {
                let sha = if phase == 1 { &sha_b_bg } else { &sha_c_bg };
                let body = serde_json::json!({"object":{"sha": sha, "type": "commit"}}).to_string();
                respond_http(&mut s, "200 OK", "", &body).unwrap();
            } else if path.contains(&format!("{sha_a_bg}...{sha_b_bg}"))
                || path.contains(&format!("{sha_b_bg}...{sha_c_bg}"))
            {
                respond_http(
                    &mut s,
                    "200 OK",
                    "",
                    &serde_json::json!({"status": "ahead"}).to_string(),
                )
                .unwrap();
            } else if path.contains(&format!("{sha_b_bg}...{sha_a_bg}")) {
                respond_http(
                    &mut s,
                    "200 OK",
                    "",
                    &serde_json::json!({"status": "behind"}).to_string(),
                )
                .unwrap();
            } else {
                panic!("unexpected loopback request path: {path}");
            }
        }
    });

    let (_dir, home, config, env) = setup_edge_poll_home(&base)?;
    let mut state = SelfUpdateState::default();
    let active = format!("0.1.0+local.{sha_b}");

    let t0: Timestamp = "2030-01-01T12:00:00Z".parse()?;
    let meter = instrukt_outside::CallMeter::new();
    let cx0 = PassContext {
        home: &home,
        config: &config,
        env: &env,
        company: None,
        meter: Some(&meter),
        now: t0,
    };

    assert_eq!(
        poll_channel(&cx0, &mut state, &active, None),
        PollAction::UpToDate
    );
    assert_eq!(state.etag.as_deref(), Some("\"etag-a\""));

    let t1: Timestamp = "2030-01-01T12:06:00Z".parse()?;
    let cx1 = PassContext { now: t1, ..cx0 };
    assert_eq!(
        poll_channel(&cx1, &mut state, &active, None),
        PollAction::UpToDate
    );

    let t2: Timestamp = "2030-01-01T12:12:00Z".parse()?;
    let cx2 = PassContext { now: t2, ..cx0 };
    let PollAction::Install(install) = poll_channel(&cx2, &mut state, &active, None) else {
        panic!("expected rejoin Install for equal-commit published edge");
    };
    assert_eq!(
        install.expected_release,
        format!("0.1.0+edge.{}", &sha_b[..12])
    );
    assert!(state.etag.is_none());

    server.join().unwrap();

    let snap = meter.drain();
    let release_calls: u64 = snap
        .counts
        .iter()
        .filter(|r| r.caller == "runner.self_update")
        .map(|r| r.count)
        .sum();
    let ancestry_calls: u64 = snap
        .counts
        .iter()
        .filter(|r| r.caller == "runner.self_update.ancestry" && r.charged)
        .map(|r| r.count)
        .sum();
    assert_eq!(release_calls, 5);
    assert_eq!(ancestry_calls, 7);
    Ok(())
}

#[test]
fn local_edge_poll_rejoins_when_published_edge_supersedes_active_local() -> TestResult {
    let target = host_target_triple()?;
    let sha_active = "2".repeat(40);
    let sha_published = "3".repeat(40);
    let sum = "b".repeat(64);
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let base = format!("http://{addr}");

    let base_bg = base.clone();
    let sha_active_bg = sha_active.clone();
    let sha_pub_bg = sha_published.clone();
    let server = std::thread::spawn(move || {
        // release + SHA256SUMS + ref/tags/edge(C) + ref/heads/main(C) [elides main compare] + compare(B..C=ahead) = 5 reqs
        for _ in 0..5 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("");
            if path == "/repos/InstruktAI/instrukt/releases/tags/edge" {
                let body = edge_release_payload(&base_bg, "/dl/sums-c", &sha_pub_bg[..12], target);
                respond_http(&mut s, "200 OK", "ETag: \"etag-c\"\r\n", &body).unwrap();
            } else if path == "/dl/sums-c" {
                let text = format!(
                    "{sum}  instrukt-v0.1.0-edge.{}-{target}.tar.gz\n",
                    &sha_pub_bg[..12]
                );
                respond_http(&mut s, "200 OK", "", &text).unwrap();
            } else if path == "/repos/InstruktAI/instrukt/git/ref/tags/edge"
                || path == "/repos/InstruktAI/instrukt/git/ref/heads/main"
            {
                let body =
                    serde_json::json!({"object":{"sha": sha_pub_bg, "type": "commit"}}).to_string();
                respond_http(&mut s, "200 OK", "", &body).unwrap();
            } else if path.contains(&format!("{sha_active_bg}...{sha_pub_bg}")) {
                respond_http(
                    &mut s,
                    "200 OK",
                    "",
                    &serde_json::json!({"status": "ahead"}).to_string(),
                )
                .unwrap();
            } else {
                panic!("unexpected loopback request path: {path}");
            }
        }
    });

    let (_dir, home, config, env) = setup_edge_poll_home(&base)?;
    let mut state = SelfUpdateState::default();
    let active = format!("0.1.0+local.{sha_active}");
    let now: Timestamp = "2030-01-01T12:00:00Z".parse()?;
    let cx = PassContext {
        home: &home,
        config: &config,
        env: &env,
        company: None,
        meter: None,
        now,
    };

    let PollAction::Install(install) = poll_channel(&cx, &mut state, &active, None) else {
        panic!("expected rejoin Install when published edge supersedes active local build");
    };
    assert_eq!(
        install.expected_release,
        format!("0.1.0+edge.{}", &sha_published[..12])
    );
    assert!(state.etag.is_none());

    server.join().unwrap();
    Ok(())
}

#[test]
fn local_edge_poll_treats_edge_tag_prefix_mismatch_as_temporary_unavailable() -> TestResult {
    let target = host_target_triple()?;
    let sha_active = "2".repeat(40);
    let sha_manifest = "3".repeat(40);
    let sha_tag_other = "4".repeat(40);
    let sum = "c".repeat(64);
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let base = format!("http://{addr}");

    let base_bg = base.clone();
    let sha_manifest_bg = sha_manifest.clone();
    let sha_tag_bg = sha_tag_other.clone();
    let server = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("");
            if path == "/repos/InstruktAI/instrukt/releases/tags/edge" {
                let body =
                    edge_release_payload(&base_bg, "/dl/sums", &sha_manifest_bg[..12], target);
                respond_http(&mut s, "200 OK", "ETag: \"etag-m\"\r\n", &body).unwrap();
            } else if path == "/dl/sums" {
                let text = format!(
                    "{sum}  instrukt-v0.1.0-edge.{}-{target}.tar.gz\n",
                    &sha_manifest_bg[..12]
                );
                respond_http(&mut s, "200 OK", "", &text).unwrap();
            } else if path == "/repos/InstruktAI/instrukt/git/ref/tags/edge" {
                let body =
                    serde_json::json!({"object":{"sha": sha_tag_bg, "type": "commit"}}).to_string();
                respond_http(&mut s, "200 OK", "", &body).unwrap();
            } else {
                panic!("unexpected loopback request path: {path}");
            }
        }
    });

    let (_dir, home, config, env) = setup_edge_poll_home(&base)?;
    let mut state = SelfUpdateState::default();
    let active = format!("0.1.0+local.{sha_active}");
    let now: Timestamp = "2030-01-01T12:00:00Z".parse()?;
    let cx = PassContext {
        home: &home,
        config: &config,
        env: &env,
        company: None,
        meter: None,
        now,
    };

    assert!(matches!(
        poll_channel(&cx, &mut state, &active, None),
        PollAction::TemporaryUnavailable(_)
    ));
    assert!(
        state.etag.is_none(),
        "transient tag mismatch must not cache release ETag"
    );

    server.join().unwrap();
    Ok(())
}

#[test]
fn local_edge_poll_preserves_retry_after_on_ancestry_429() -> TestResult {
    let target = host_target_triple()?;
    let sha_active = "2".repeat(40);
    let sha_manifest = "3".repeat(40);
    let sum = "d".repeat(64);
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = listener.local_addr()?;
    let base = format!("http://{addr}");

    let base_bg = base.clone();
    let sha_manifest_bg = sha_manifest.clone();
    let server = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("");
            if path == "/repos/InstruktAI/instrukt/releases/tags/edge" {
                let body =
                    edge_release_payload(&base_bg, "/dl/sums", &sha_manifest_bg[..12], target);
                respond_http(&mut s, "200 OK", "ETag: \"etag-r\"\r\n", &body).unwrap();
            } else if path == "/dl/sums" {
                let text = format!(
                    "{sum}  instrukt-v0.1.0-edge.{}-{target}.tar.gz\n",
                    &sha_manifest_bg[..12]
                );
                respond_http(&mut s, "200 OK", "", &text).unwrap();
            } else if path == "/repos/InstruktAI/instrukt/git/ref/tags/edge" {
                respond_http(&mut s, "429 Too Many Requests", "Retry-After: 900\r\n", "").unwrap();
            } else {
                panic!("unexpected loopback request path: {path}");
            }
        }
    });

    let (_dir, home, config, env) = setup_edge_poll_home(&base)?;
    let mut state = SelfUpdateState::default();
    let active = format!("0.1.0+local.{sha_active}");
    let now: Timestamp = "2030-01-01T12:00:00Z".parse()?;
    let cx = PassContext {
        home: &home,
        config: &config,
        env: &env,
        company: None,
        meter: None,
        now,
    };

    assert!(matches!(
        poll_channel(&cx, &mut state, &active, None),
        PollAction::TemporaryUnavailable(_)
    ));
    assert_eq!(
        state.next_poll_at,
        Some(now + SignedDuration::from_secs(900))
    );
    assert!(state.etag.is_none());

    server.join().unwrap();
    Ok(())
}
