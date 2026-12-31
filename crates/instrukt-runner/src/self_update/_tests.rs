use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
use instrukt_core::fsx;
use instrukt_core::interfaces::{
    SelfUpdateStanding as _, UpdateAssessment, UpdateFailureStage, UpdateStandingStatus,
};
use sha2::{Digest as _, Sha256};

use super::*;

#[test]
fn failed_install_does_not_persist_candidate_etag_so_next_due_poll_retries() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let target = host_target_triple().unwrap();
    let archive_name = format!("instrukt-v0.1.1-{target}.tar.gz");
    let releases_json = serde_json::json!([{
        "tag_name": "v0.1.1",
        "draft": false,
        "prerelease": false,
        "html_url": "https://github.com/InstruktAI/instrukt/releases/tag/v0.1.1",
        "assets": [
            {
                "name": "SHA256SUMS",
                "state": "uploaded",
                "browser_download_url": format!("{base}/downloads/SHA256SUMS"),
                "updated_at": "2030-01-01T11:00:00Z",
                "size": 12
            },
            {
                "name": archive_name,
                "state": "uploaded",
                "browser_download_url": format!("{base}/downloads/{archive_name}"),
                "updated_at": "2030-01-01T11:00:00Z",
                "size": 100
            }
        ]
    }])
    .to_string();

    let server = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let has_matching_etag = req.lines().any(|line| {
                line.to_ascii_lowercase()
                    .contains("if-none-match: \"etag-v011\"")
            });
            if has_matching_etag {
                let resp =
                    "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                stream.write_all(resp.as_bytes()).unwrap();
            } else {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"etag-v011\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    releases_json.len(),
                    releases_json
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();
    let yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: stable\ngithub:\n  api_url: {base}\n"
    );
    fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
    let config = Configuration::load_global(&home).unwrap();
    let env = Env::from_pairs(std::iter::empty::<(&str, &str)>());
    let mut state = SelfUpdateState::default();

    // First poll discovers v0.1.1 but must NOT persist the candidate ETag
    // before binary installation succeeds.
    let t0: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let cx0 = PassContext {
        home: &home,
        config: &config,
        env: &env,
        company: None,
        meter: None,
        now: t0,
    };
    let first = poll_channel(&cx0, &mut state, "0.1.0", None);
    assert!(matches!(first, PollAction::Install(_)));
    assert!(
        state.etag.is_none(),
        "candidate ETag must remain uncommitted until install succeeds"
    );

    // Next due poll after a failed install retries with a full 200 instead
    // of sending If-None-Match and getting locked behind 304 Not Modified.
    let t1: Timestamp = "2030-01-01T12:06:00Z".parse().unwrap();
    let cx1 = PassContext { now: t1, ..cx0 };
    let second = poll_channel(&cx1, &mut state, "0.1.0", None);
    let PollAction::Install(retried) = second else {
        panic!("expected retry PollAction::Install, got {second:?}");
    };
    assert_eq!(retried.response_etag.as_deref(), Some("\"etag-v011\""));
    assert!(state.etag.is_none());

    // Once installation commits the candidate's response_etag, the following
    // due poll sends If-None-Match and receives 304 Not Modified.
    state.etag = retried.response_etag;
    let t2: Timestamp = "2030-01-01T12:12:00Z".parse().unwrap();
    let cx2 = PassContext { now: t2, ..cx0 };
    let third = poll_channel(&cx2, &mut state, "0.1.1", None);
    assert!(matches!(third, PollAction::UpToDate));

    server.join().unwrap();
}

#[test]
fn persist_state_reports_false_when_state_file_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();
    assert!(persist_state(&home, &SelfUpdateState::default(), "test_ok"));

    // Replace state/self-update.json with a symlink so write_state fails.
    let outside = dir.path().join("outside.json");
    std::fs::write(&outside, "{}").unwrap();
    std::fs::remove_file(home.self_update_state_file()).unwrap();
    std::os::unix::fs::symlink(&outside, home.self_update_state_file()).unwrap();
    assert!(!persist_state(
        &home,
        &SelfUpdateState::default(),
        "test_symlink_refused"
    ));
}

#[test]
fn acquire_self_update_lock_returns_none_on_contention_and_io_error() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();

    let held = acquire_self_update_lock(&home, "first").unwrap();
    assert!(
        acquire_self_update_lock(&home, "contended").is_none(),
        "held self-update lock must report contention"
    );
    drop(held);

    // Blocking the state directory with a regular file forces an I/O error
    // when opening state/self-update.lock.
    let bad_dir = tempfile::tempdir().unwrap();
    let bad_home = Home::at_user_home(bad_dir.path().to_path_buf());
    std::fs::create_dir_all(bad_home.root()).unwrap();
    std::fs::write(bad_home.state_dir(), b"not-a-directory").unwrap();
    assert!(acquire_self_update_lock(&bad_home, "io_error").is_none());
}

#[test]
fn convergence_failure_preserves_new_binary_backup_and_surfaces_unhealthy_standing() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();

    let install_dir = dir.path().join("install-bin");
    std::fs::create_dir_all(&install_dir).unwrap();
    let target_bin = install_dir.join("instrukt");
    std::fs::write(&target_bin, "#!/bin/sh\necho original-0.1.0\n").unwrap();
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let call_log = dir.path().join("converge-calls.log");
    let notify_log = dir.path().join("notify.log");
    let notify_script = dir.path().join("notify.sh");
    std::fs::write(
        &notify_script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"{}\"\n",
            notify_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&notify_script, std::fs::Permissions::from_mode(0o700)).unwrap();

    // Build a canonical v0.1.1 release archive whose `install` writes a
    // pre-migrate backup marker and fails with exit code 1.
    let target_triple = host_target_triple().unwrap();
    let root_name = format!("instrukt-v0.1.1-{target_triple}");
    let archive_name = format!("{root_name}.tar.gz");
    let pkg_dir = tempfile::tempdir().unwrap();
    let root_dir = pkg_dir.path().join(&root_name);
    std::fs::create_dir_all(&root_dir).unwrap();
    let stub_script = format!(
        "#!/bin/sh\n\
         set -eu\n\
         log=\"{log}\"\n\
         if [ \"${{1:-}}\" = \"--version\" ]; then\n\
           printf 'instrukt 0.1.1\\n'\n\
           exit 0\n\
         fi\n\
         if [ \"${{1:-}}\" = \"install\" ]; then\n\
           printf 'install\\n' >> \"$log\"\n\
           mkdir -p \"$INSTRUKT_HOME/backups/pre-migrate-test\"\n\
           printf 'preserved\\n' > \"$INSTRUKT_HOME/backups/pre-migrate-test/marker\"\n\
           exit 1\n\
         fi\n\
         exit 0\n",
        log = call_log.display(),
    );
    let stub_path = root_dir.join("instrukt");
    std::fs::write(&stub_path, &stub_script).unwrap();
    std::fs::set_permissions(&stub_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(root_dir.join("README.md"), "# instrukt\n").unwrap();

    let archive_path = pkg_dir.path().join(&archive_name);
    let tar_status = Command::new("tar")
        .args([
            "-czf",
            archive_path.to_str().unwrap(),
            "-C",
            pkg_dir.path().to_str().unwrap(),
            &root_name,
        ])
        .status()
        .unwrap();
    assert!(tar_status.success());
    let archive_bytes = std::fs::read(&archive_path).unwrap();
    let archive_sha = hex::encode(Sha256::digest(&archive_bytes));
    let checksums_body = format!("{archive_sha}  {archive_name}\n").into_bytes();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let releases_json = serde_json::json!([{
        "tag_name": "v0.1.1",
        "draft": false,
        "prerelease": false,
        "html_url": "https://github.com/InstruktAI/instrukt/releases/tag/v0.1.1",
        "assets": [
            {
                "name": "SHA256SUMS",
                "browser_download_url": format!("{base}/downloads/SHA256SUMS"),
                "updated_at": "2030-01-01T11:00:00Z",
                "size": checksums_body.len()
            },
            {
                "name": archive_name,
                "browser_download_url": format!("{base}/downloads/{archive_name}"),
                "updated_at": "2030-01-01T11:00:00Z",
                "size": archive_bytes.len()
            }
        ]
    }])
    .to_string()
    .into_bytes();

    let server = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or_default();
            let (content_type, body): (&str, &[u8]) = if path.contains("/releases") {
                ("application/json", &releases_json)
            } else if path.ends_with("SHA256SUMS") {
                ("text/plain; charset=utf-8", &checksums_body)
            } else {
                ("application/octet-stream", &archive_bytes)
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
        }
    });

    let yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: stable\ngithub:\n  api_url: {base}\nrunner:\n  notify: {}\n",
        notify_script.display()
    );
    fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
    let config = Configuration::load_global(&home).unwrap();
    let env = Env::from_pairs(std::iter::empty::<(&str, &str)>());
    let t0: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();

    // Drive verified replacement into the non-service convergence-failure branch.
    let cx = PassContext {
        home: &home,
        config: &config,
        env: &env,
        company: None,
        meter: None,
        now: t0,
    };
    let mut state = SelfUpdateState::default();
    let PollAction::Install(target) = poll_channel(&cx, &mut state, "0.1.0", None) else {
        panic!("expected PollAction::Install for v0.1.1");
    };
    let destination = _install::InstallDestination::Isolated {
        path: target_bin.clone(),
    };
    assert!(!_converge::apply_published_target(
        &cx,
        &mut state,
        &destination,
        *target,
        PassMode::Inline {
            from_service: false,
            admitted: None,
        },
        None,
        true,
    ));
    server.join().unwrap();

    // New binary stayed installed (no automatic rollback), only `install` ran,
    // and pre-migrate backup remained intact.
    let version_out = Command::new(&target_bin).arg("--version").output().unwrap();
    assert!(version_out.status.success());
    insta::assert_snapshot!(
        String::from_utf8(version_out.stdout).unwrap().trim(),
        @"instrukt 0.1.1"
    );
    insta::assert_snapshot!(std::fs::read_to_string(&call_log).unwrap().trim(), @"install");
    assert!(
        home.root()
            .join("backups/pre-migrate-test/marker")
            .is_file(),
        "pre-migrate backup must remain intact after convergence failure"
    );

    // Local standing surfaces Failed / Converge / Unhealthy with redacted error.
    let standing = Standing.standing(&home).unwrap();
    assert_eq!(standing.standing, UpdateStandingStatus::Failed);
    assert_eq!(standing.failure_stage, Some(UpdateFailureStage::Converge));
    assert_eq!(standing.assessment, UpdateAssessment::Unhealthy);
    assert!(
        standing
            .last_error
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    );

    // `events status` projection surfaces Failed standing and non-empty repair_door.
    let ev_json = events_status_json(&home);
    assert_eq!(ev_json["standing"], UpdateStandingStatus::Failed.as_str());
    assert!(
        ev_json["repair_door"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );

    // Unattended anomaly notification fired once for the convergence failure.
    insta::assert_snapshot!(
        std::fs::read_to_string(&notify_log).unwrap().trim(),
        @"self-update:failed:converge:0.1.1"
    );
}

#[test]
fn poll_failure_clears_on_answered_poll_while_preserving_notified_episode() {
    let active = instrukt_core::BUILD_VERSION;
    let make_failed = |stage: RecordedFailureStage| SelfUpdateState {
        last_outcome: Some(UpdateOutcome::Failed),
        failure_stage: Some(stage),
        last_error: Some("earlier error".into()),
        notified_failure_episode: Some(format!("{}:{active}", stage.stage().as_str())),
        ..SelfUpdateState::default()
    };

    let mut poll_up = make_failed(RecordedFailureStage::Poll);
    settle_failure_after_poll(&mut poll_up, &PollAction::UpToDate, false);
    assert_eq!(poll_up.last_outcome, Some(UpdateOutcome::Ok));
    assert_eq!(poll_up.failure_stage, None);
    assert_eq!(poll_up.last_error, None);
    assert_eq!(
        poll_up.notified_failure_episode.as_deref(),
        Some(format!("poll:{active}").as_str())
    );

    let dummy_install = PollAction::Install(Box::new(InstallTarget {
        channel: ReleaseChannel::Stable,
        expected_release: "9.9.9".into(),
        tag: "v9.9.9".into(),
        checksums_url: String::new(),
        preloaded_checksums: None,
        archive_url: None,
        archive_name: None,
        expected_sha256: None,
        asset_updated_at: None,
        response_etag: None,
        assets: Vec::new(),
    }));
    let mut poll_offer = make_failed(RecordedFailureStage::Poll);
    settle_failure_after_poll(&mut poll_offer, &dummy_install, false);
    assert_eq!(poll_offer.last_outcome, Some(UpdateOutcome::Ok));
    assert_eq!(poll_offer.failure_stage, None);
    assert_eq!(
        poll_offer.notified_failure_episode.as_deref(),
        Some(format!("poll:{active}").as_str())
    );
}

#[test]
fn install_failure_clears_only_on_up_to_date_and_converge_or_assessment_never_clear_on_poll() {
    let active = instrukt_core::BUILD_VERSION;
    let make_failed = |stage: RecordedFailureStage| SelfUpdateState {
        last_outcome: Some(UpdateOutcome::Failed),
        failure_stage: Some(stage),
        last_error: Some("earlier error".into()),
        notified_failure_episode: Some(format!("{}:{active}", stage.stage().as_str())),
        ..SelfUpdateState::default()
    };

    let mut install_up = make_failed(RecordedFailureStage::Install(
        InstallFailureSource::Published,
    ));
    settle_failure_after_poll(&mut install_up, &PollAction::UpToDate, false);
    assert_eq!(install_up.last_outcome, Some(UpdateOutcome::Ok));
    assert_eq!(install_up.failure_stage, None);
    assert_eq!(
        install_up.notified_failure_episode.as_deref(),
        Some(format!("install:{active}").as_str())
    );

    // When a local obstruction still holds, an unchanged published UpToDate
    // must NOT clear the recorded Install failure.
    let mut local_blocked = make_failed(RecordedFailureStage::Install(InstallFailureSource::Local));
    settle_failure_after_poll(&mut local_blocked, &PollAction::UpToDate, true);
    assert_eq!(local_blocked.last_outcome, Some(UpdateOutcome::Failed));
    assert_eq!(
        local_blocked.failure_stage,
        Some(RecordedFailureStage::Install(InstallFailureSource::Local))
    );

    let dummy_install = PollAction::Install(Box::new(InstallTarget {
        channel: ReleaseChannel::Stable,
        expected_release: "9.9.9".into(),
        tag: "v9.9.9".into(),
        checksums_url: String::new(),
        preloaded_checksums: None,
        archive_url: None,
        archive_name: None,
        expected_sha256: None,
        asset_updated_at: None,
        response_etag: None,
        assets: Vec::new(),
    }));
    let mut install_offer = make_failed(RecordedFailureStage::Install(
        InstallFailureSource::Published,
    ));
    settle_failure_after_poll(&mut install_offer, &dummy_install, false);
    assert_eq!(install_offer.last_outcome, Some(UpdateOutcome::Failed));
    assert_eq!(
        install_offer.failure_stage,
        Some(RecordedFailureStage::Install(
            InstallFailureSource::Published
        ))
    );

    let mut converge = make_failed(RecordedFailureStage::Converge);
    settle_failure_after_poll(&mut converge, &PollAction::UpToDate, false);
    assert_eq!(converge.last_outcome, Some(UpdateOutcome::Failed));
    assert_eq!(converge.failure_stage, Some(RecordedFailureStage::Converge));

    let mut assessment = make_failed(RecordedFailureStage::Assessment);
    settle_failure_after_poll(&mut assessment, &PollAction::UpToDate, false);
    assert_eq!(assessment.last_outcome, Some(UpdateOutcome::Failed));
    assert_eq!(
        assessment.failure_stage,
        Some(RecordedFailureStage::Assessment)
    );

    let mut poll_unavail = make_failed(RecordedFailureStage::Poll);
    settle_failure_after_poll(
        &mut poll_unavail,
        &PollAction::TemporaryUnavailable("503".into()),
        false,
    );
    assert_eq!(poll_unavail.last_outcome, Some(UpdateOutcome::Failed));
    assert_eq!(poll_unavail.failure_stage, Some(RecordedFailureStage::Poll));
}

#[test]
fn record_local_obstruction_preserves_active_converge_and_assessment_failures() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();
    let yaml = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: edge\n");
    fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
    let config = Configuration::load_global(&home).unwrap();
    let env = Env::default();
    let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let cx = PassContext {
        home: &home,
        config: &config,
        env: &env,
        company: None,
        meter: None,
        now,
    };

    for stage in [
        RecordedFailureStage::Converge,
        RecordedFailureStage::Assessment,
    ] {
        let mut state = SelfUpdateState {
            last_outcome: Some(UpdateOutcome::Failed),
            failure_stage: Some(stage),
            last_error: Some("post-install failure must stay visible".into()),
            ..Default::default()
        };
        _local_pass::record_local_obstruction(
            &cx,
            &mut state,
            "hooks missing",
            "0.1.0+edge.aaaaaaaaaaaa",
        );
        assert_eq!(state.failure_stage, Some(stage));
        assert_eq!(
            state.last_error.as_deref(),
            Some("post-install failure must stay visible")
        );
    }

    let mut clean = SelfUpdateState::default();
    _local_pass::record_local_obstruction(
        &cx,
        &mut clean,
        "hooks missing",
        "0.1.0+edge.aaaaaaaaaaaa",
    );
    assert_eq!(clean.last_outcome, Some(UpdateOutcome::Failed));
    assert_eq!(
        clean.failure_stage,
        Some(RecordedFailureStage::Install(InstallFailureSource::Local))
    );
    assert_eq!(clean.last_error.as_deref(), Some("hooks missing"));
}
