//! Golden pre-change `state/self-update.json` v1 compatibility test (`TQ-11`).
//! Verifies that a schema-version-1 file written before `failed_local_build`
//! existed decodes cleanly through production `read_state`, preserves every
//! validator, history, hold, and convergence fact, and round-trips cleanly.

use instrukt_core::config::ReleaseChannel;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::interfaces::UpdateAssessment;
use instrukt_runner::self_update::{
    ConvergenceStage, FailedLocalBuild, LocalFailureCause, STATE_SCHEMA_VERSION, read_state,
    write_state,
};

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
        commit: "c".repeat(40),
        cause: LocalFailureCause::Disk {
            required_free_bytes: 25 * 1024 * 1024 * 1024,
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
