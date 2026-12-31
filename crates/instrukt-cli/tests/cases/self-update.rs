//! `project/instrukt/spec/feature/runner/self-update`: channel-gated automatic
//! binary self-update, idempotency, failure preservation, and breaking-release
//! hold with local platform-event handoff.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context as _, Result};
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, ReleaseChannel};
use instrukt_core::fsx::LockGuard;
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage, UpdateStandingStatus};
use instrukt_runner::events::ReleaseHeld;
use instrukt_runner::self_update::{
    ConvergenceStage, RELEASE_REPOSITORY, SelfUpdateState, host_target_triple,
};
use sha2::{Digest as _, Sha256};

use crate::common::github::{CannedResponse, FakeGitHub, ReleaseAssetSeed, ReleaseSeed};
use crate::common::{self, TestEnv};

#[path = "self-update/checkout.rs"]
mod checkout;
#[path = "self-update/cost.rs"]
mod cost;
#[path = "self-update/maintenance.rs"]
mod maintenance;

/// Builds a canonical `instrukt-v<file_version>-<target>.tar.gz` archive
/// containing `<root>/instrukt` (an executable shell script stub) and
/// `<root>/README.md`, returning `(archive_name, bytes, sha256_hex)`.
fn build_release_archive(
    file_version: &str,
    stub_script: &str,
) -> Result<(String, Vec<u8>, String)> {
    let target = host_target_triple()?;
    let root_name = format!("instrukt-v{file_version}-{target}");
    let archive_name = format!("{root_name}.tar.gz");
    let temp = tempfile::tempdir()?;
    let root_dir = temp.path().join(&root_name);
    std::fs::create_dir_all(&root_dir)?;

    let bin_path = root_dir.join("instrukt");
    std::fs::write(&bin_path, stub_script)?;
    std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755))?;
    std::fs::write(root_dir.join("README.md"), "# instrukt\n")?;

    let archive_path = temp.path().join(&archive_name);
    let status = Command::new("tar")
        .args([
            "-czf",
            archive_path.to_str().context("archive path utf-8")?,
            "-C",
            temp.path().to_str().context("temp path utf-8")?,
            &root_name,
        ])
        .status()?;
    assert!(status.success(), "tar failed building release archive");
    let bytes = std::fs::read(&archive_path)?;
    let sha256 = hex::encode(Sha256::digest(&bytes));
    Ok((archive_name, bytes, sha256))
}

/// `path`, directly in the test's own folder, as a stand-in program names it.
/// The program finds the folder when it runs, so its text is the same in every
/// test: macOS assesses a program whose text it has not seen before running it.
fn found_by_program(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    format!(
        "${{INSTRUKT_HOME%/home/.instrukt}}/{}",
        name.to_string_lossy()
    )
}

fn stub_binary(reported_version: &str, log_path: &Path) -> String {
    format!(
        "#!/bin/sh\n\
         set -eu\n\
         if [ \"${{1:-}}\" = \"--version\" ]; then\n\
           printf 'instrukt {ver}\\n'\n\
           exit 0\n\
         fi\n\
         log=\"{log}\"\n\
         if [ \"${{1:-}}\" = \"install\" ] && [ \"${{2:-}}\" = \"--check\" ]; then\n\
           printf 'install-check\\n' >> \"$log\"\n\
           exit 0\n\
         fi\n\
         if [ \"${{1:-}}\" = \"install\" ] && [ \"${{2:-}}\" = \"--self-update-from-service\" ]; then\n\
           printf 'install-from-service\\n' >> \"$log\"\n\
           exit 0\n\
         fi\n\
         if [ \"${{1:-}}\" = \"install\" ]; then\n\
           printf 'install\\n' >> \"$log\"\n\
           exit 0\n\
         fi\n\
         exit 0\n",
        log = found_by_program(log_path),
        ver = reported_version,
    )
}

fn publish_release(
    fake: &FakeGitHub,
    tag_name: &str,
    archive_name: String,
    archive_bytes: Vec<u8>,
    checksums_text: String,
    updated_at: Option<&str>,
) -> Result<()> {
    fake.set_release(
        RELEASE_REPOSITORY,
        ReleaseSeed {
            tag_name: tag_name.to_owned(),
            draft: false,
            prerelease: false,
            assets: vec![
                ReleaseAssetSeed {
                    name: "SHA256SUMS".into(),
                    bytes: checksums_text.into_bytes(),
                    content_type: "text/plain; charset=utf-8",
                    updated_at: updated_at.map(str::to_owned),
                },
                ReleaseAssetSeed {
                    name: archive_name,
                    bytes: archive_bytes,
                    content_type: "application/octet-stream",
                    updated_at: updated_at.map(str::to_owned),
                },
            ],
        },
    )?;
    Ok(())
}

fn configure_machine(
    env: &mut TestEnv,
    fake: &FakeGitHub,
    channel: ReleaseChannel,
    notify_script: Option<&Path>,
) -> Result<PathBuf> {
    let install_dir = env.path("install-bin");
    std::fs::create_dir_all(&install_dir)?;
    env.set_env(
        "INSTRUKT_INSTALL_DIR",
        install_dir.to_str().context("install dir utf-8")?,
    );

    std::fs::create_dir_all(env.instrukt_home())?;
    let mut lines = vec![
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}"),
        format!("channel: {}", channel.as_str()),
        "modules:".to_owned(),
        "  history: false".to_owned(),
        "github:".to_owned(),
        format!("  api_url: {}", fake.url()),
        "runner:".to_owned(),
        "  runtime: t3".to_owned(),
    ];
    if let Some(script) = notify_script {
        lines.push(format!("  notify: {}", script.display()));
    }
    lines.push(String::new());
    std::fs::write(env.instrukt_home().join("instrukt.yaml"), lines.join("\n"))?;
    Ok(install_dir.join("instrukt"))
}

fn status_json(env: &TestEnv) -> Result<serde_json::Value> {
    let out = env.run(env.home(), ["status", "--json"]).success();
    Ok(serde_json::from_slice(&out.get_output().stdout)?)
}

fn write_notify_script(env: &TestEnv) -> Result<(PathBuf, PathBuf)> {
    let notify_log = env.path("notify.log");
    let notify_script = env.path("notify.sh");
    std::fs::write(
        &notify_script,
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"${0%/*}/notify.log\"\n",
    )?;
    std::fs::set_permissions(&notify_script, std::fs::Permissions::from_mode(0o700))?;
    Ok((notify_log, notify_script))
}

fn install_edge_baseline(
    env: &TestEnv,
    fake: &FakeGitHub,
    target_bin: &Path,
    sha12: &str,
    log_name: &str,
) -> Result<()> {
    let baseline_log = env.path(log_name);
    let baseline_stub = stub_binary(&format!("0.1.0+edge.{sha12}"), &baseline_log);
    std::fs::write(target_bin, &baseline_stub)?;
    std::fs::set_permissions(target_bin, std::fs::Permissions::from_mode(0o755))?;
    publish_edge_release(fake, "0.1.0", sha12, &baseline_stub, "2030-01-01T11:00:00Z")
}

fn run_version(binary: &Path) -> Result<String> {
    let out = Command::new(binary).arg("--version").output()?;
    assert!(out.status.success(), "installed binary --version failed");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn parse_pkg_semver() -> Result<(u64, u64, u64)> {
    let mut parts = env!("CARGO_PKG_VERSION").split('.');
    let major = parts
        .next()
        .context("missing major version")?
        .parse::<u64>()?;
    let minor = parts
        .next()
        .context("missing minor version")?
        .parse::<u64>()?;
    let patch = parts
        .next()
        .context("missing patch version")?
        .parse::<u64>()?;
    Ok((major, minor, patch))
}

fn next_patch_version() -> Result<String> {
    let (maj, min, pat) = parse_pkg_semver()?;
    Ok(format!("{maj}.{min}.{}", pat + 1))
}

fn next_breaking_version() -> Result<String> {
    let (maj, min, _) = parse_pkg_semver()?;
    if maj == 0 {
        Ok(format!("0.{}.0", min + 1))
    } else {
        Ok(format!("{}.0.0", maj + 1))
    }
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU1
#[test]
fn compatible_update_applies_converges_and_assesses_automatically() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;
    let call_log = env.path("install-calls.log");

    let candidate = next_patch_version()?;
    let tag = format!("v{candidate}");
    let (archive_name, archive_bytes, sha256) =
        build_release_archive(&candidate, &stub_binary(&candidate, &call_log))?;
    publish_release(
        &fake,
        &tag,
        archive_name.clone(),
        archive_bytes,
        format!("{sha256}  {archive_name}\n"),
        Some("2030-01-01T11:00:00Z"),
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    assert_eq!(run_version(&target_bin)?, format!("instrukt {candidate}"));
    insta::assert_snapshot!(
        std::fs::read_to_string(&call_log)?.trim(),
        @"
    install
    install-check
    "
    );
    let standing = status_json(&env)?;
    assert_eq!(
        standing["self_update"]["channel"],
        ReleaseChannel::Stable.as_str()
    );
    assert_eq!(
        standing["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert_eq!(
        standing["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );
    assert_eq!(standing["self_update"]["assessed_release"], candidate);
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU2
#[test]
fn duplicate_older_and_not_modified_signals_absorb_idempotently() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;
    let sentinel = b"#!/bin/sh\necho sentinel-initial\n";
    std::fs::write(&target_bin, sentinel)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;

    let dummy_log = env.path("unused.log");
    let current = instrukt_core::BUILD_VERSION;
    let (name_same, bytes_same, sha_same) =
        build_release_archive(current, &stub_binary(current, &dummy_log))?;
    publish_release(
        &fake,
        &format!("v{current}"),
        name_same.clone(),
        bytes_same,
        format!("{sha_same}  {name_same}\n"),
        Some("2030-01-01T10:00:00Z"),
    )?;
    let (name_old, bytes_old, sha_old) =
        build_release_archive("0.0.9", &stub_binary("0.0.9", &dummy_log))?;
    publish_release(
        &fake,
        "v0.0.9",
        name_old.clone(),
        bytes_old,
        format!("{sha_old}  {name_old}\n"),
        Some("2029-12-01T10:00:00Z"),
    )?;

    // Duplicate active release (0.1.0) and older release (0.0.9): zero reinstall.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(std::fs::read(&target_bin)?, sentinel);
    assert!(!dummy_log.exists());

    // Next due wake against unchanged releases returns 304 Not Modified via If-None-Match.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:06:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(std::fs::read(&target_bin)?, sentinel);
    assert!(
        fake.requests().unwrap().iter().any(|req| {
            req.method == "GET"
                && req.path == format!("/repos/{RELEASE_REPOSITORY}/releases")
                && req.header("if-none-match").is_some()
                && req.status == 304
        }),
        "expected conditional 304 Not Modified on second stable poll"
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU3
#[test]
fn verification_failure_preserves_active_binary_and_surfaces_standing() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let (notify_log, notify_script) = write_notify_script(&env)?;

    let target_bin = configure_machine(
        &mut env,
        &fake,
        ReleaseChannel::Stable,
        Some(&notify_script),
    )?;
    let original = b"#!/bin/sh\necho original-0.1.0\n";
    std::fs::write(&target_bin, original)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;

    let call_log = env.path("calls.log");
    let candidate = next_patch_version()?;
    let tag = format!("v{candidate}");
    let (archive_name, archive_bytes, _sha256) =
        build_release_archive(&candidate, &stub_binary(&candidate, &call_log))?;
    let wrong_sha = "0".repeat(64);
    publish_release(
        &fake,
        &tag,
        archive_name.clone(),
        archive_bytes,
        format!("{wrong_sha}  {archive_name}\n"),
        Some("2030-01-01T11:00:00Z"),
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    assert_eq!(std::fs::read(&target_bin)?, original);
    assert!(!call_log.exists());
    let standing = status_json(&env)?;
    assert_eq!(
        standing["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        standing["self_update"]["failure_stage"],
        UpdateFailureStage::Install.as_str()
    );
    assert!(
        standing["self_update"]["last_error"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );

    let ev_out = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let ev_json: serde_json::Value = serde_json::from_slice(&ev_out.get_output().stdout)?;
    assert_eq!(
        ev_json["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert!(
        ev_json["self_update"]["repair_door"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    assert_eq!(
        std::fs::read_to_string(&notify_log)?.trim(),
        format!("self-update:failed:install:{candidate}")
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU4
#[test]
fn breaking_stable_release_holds_emits_local_platform_event_and_notifies_when_unsubscribed()
-> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let (notify_log, notify_script) = write_notify_script(&env)?;

    let target_bin = configure_machine(
        &mut env,
        &fake,
        ReleaseChannel::Stable,
        Some(&notify_script),
    )?;
    let original = b"#!/bin/sh\necho original-0.1.0\n";
    std::fs::write(&target_bin, original)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;

    let unused_log = env.path("unused-breaking.log");
    let breaking = next_breaking_version()?;
    let breaking_tag = format!("v{breaking}");
    let (name_b, bytes_b, sha_b) =
        build_release_archive(&breaking, &stub_binary(&breaking, &unused_log))?;
    publish_release(
        &fake,
        &breaking_tag,
        name_b.clone(),
        bytes_b,
        format!("{sha_b}  {name_b}\n"),
        Some("2030-01-01T11:00:00Z"),
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    // Active binary is untouched and the breaking version is recorded as held.
    assert_eq!(std::fs::read(&target_bin)?, original);
    assert!(!unused_log.exists());
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Held.as_str()
    );
    assert_eq!(st["self_update"]["held_release"]["version"], breaking);
    assert_eq!(st["self_update"]["held_release"]["tag"], breaking_tag);

    // Local platform event was persisted in state/instrukt.db.
    let conn = instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/instrukt.db"),
    )?;
    let count_held = || -> Result<i64> {
        Ok(conn.query_row(
            "SELECT count(*) FROM events WHERE name = ?1",
            [ReleaseHeld::EVENT_TYPE],
            |row| row.get(0),
        )?)
    };
    assert_eq!(count_held()?, 1);
    let payload: String = conn.query_row(
        "SELECT payload FROM events WHERE name = ?1",
        [ReleaseHeld::EVENT_TYPE],
        |row| row.get(0),
    )?;
    let payload_json: serde_json::Value = serde_json::from_str(&payload)?;
    assert_eq!(payload_json["held_release"], breaking);
    assert_eq!(payload_json["held_tag"], breaking_tag);
    assert_eq!(payload_json["active_release"], instrukt_core::BUILD_VERSION);

    // Unattended anomaly notification fires once when no platform subscriber is active.
    let first_notify = std::fs::read_to_string(&notify_log)?.trim().to_owned();
    assert_eq!(
        first_notify,
        format!(
            "self-update:held:{breaking_tag}:inspect-with-instrukt-status-and-upgrade-manually"
        )
    );

    // Subsequent poll deduplicates both the platform event and the notification.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:06:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(count_held()?, 1);
    assert_eq!(std::fs::read_to_string(&notify_log)?.trim(), first_notify);
    Ok(())
}

fn configure_real_install_machine(env: &mut TestEnv, fake: &FakeGitHub) -> Result<PathBuf> {
    let target = configure_machine(env, fake, ReleaseChannel::Stable, None)?;
    let body = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: stable\nmodules:\n  history: false\nrunner:\n  purge_finished_after: 90d\ngithub:\n  api_url: {}\n",
        fake.url()
    );
    std::fs::write(env.instrukt_home().join("instrukt.yaml"), body)?;
    Ok(target)
}

fn seed_private_snapshot(backups_root: &Path, name: &str, config_body: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(backups_root)?;
    std::fs::set_permissions(backups_root, std::fs::Permissions::from_mode(0o700))?;
    let dir = backups_root.join(name);
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let cfg = dir.join("instrukt.yaml");
    std::fs::write(&cfg, config_body)?;
    std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o600))?;
    Ok(dir)
}

/// Publishes a release wrapping the real `instrukt` candidate that seeds a
/// pending `instrukt.yaml` v17→v18 migration once on writing `install` entry.
fn publish_real_install_candidate(
    env: &TestEnv,
    fake: &FakeGitHub,
    log_path: Option<&Path>,
    fail_check: bool,
) -> Result<String> {
    let candidate = next_patch_version()?;
    let tag = format!("v{candidate}");
    let real_bin = env!("CARGO_BIN_EXE_instrukt");
    let marker = env.path("real-install.seeded");
    let log_line = log_path
        .map(|p| {
            format!(
                "  [ \"${{2:-}}\" = \"--self-update-from-service\" ] && printf 'install-from-service\\n' >> \"{}\"\n",
                found_by_program(p)
            )
        })
        .unwrap_or_default();
    let check_cmd = if fail_check {
        "printf 'synthetic external assessment failure\\n' >&2; exit 1".to_owned()
    } else {
        format!("exec \"{real_bin}\" \"$@\"")
    };
    let wrapper = format!(
        "#!/bin/sh\nset -eu\n\
         [ \"${{1:-}}\" = \"--version\" ] && {{ printf 'instrukt {candidate}\\n'; exit 0; }}\n\
         [ \"${{1:-}}\" = \"install\" ] && [ \"${{2:-}}\" = \"--check\" ] && {{ {check_cmd}; }}\n\
         if [ \"${{1:-}}\" = \"install\" ]; then\n\
         {log_line}\
           if [ ! -f \"{marker}\" ]; then\n\
             printf '1' > \"{marker}\"\n\
             sed 's/^schema_version: {GLOBAL_SCHEMA_VERSION}$/schema_version: 17/' \"$INSTRUKT_HOME/instrukt.yaml\" > \"$INSTRUKT_HOME/instrukt.yaml.tmp\"\n\
             mv \"$INSTRUKT_HOME/instrukt.yaml.tmp\" \"$INSTRUKT_HOME/instrukt.yaml\"\n\
           fi\n\
         fi\n\
         exec \"{real_bin}\" \"$@\"\n",
        marker = found_by_program(&marker),
    );
    let (name, bytes, sha) = build_release_archive(&candidate, &wrapper)?;
    publish_release(
        fake,
        &tag,
        name.clone(),
        bytes,
        format!("{sha}  {name}\n"),
        Some("2030-01-01T11:00:00Z"),
    )?;
    Ok(candidate)
}

/// Rule 5 wiring smoke test: real `instrukt run --service` detects a newer
/// compatible release, atomically replaces the binary, invokes
/// `install --self-update-from-service`, persists `pending_convergence` at
/// `stage: "assess"`, exits cleanly (code 0), and releases `state/runner.lock`.
#[test]
fn service_runner_update_handoff_wiring_replaces_converges_and_exits_cleanly() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_real_install_machine(&mut env, &fake)?;
    let call_log = env.path("service-handoff.log");
    let backups_root = env.instrukt_home().join("backups");
    let older = seed_private_snapshot(
        &backups_root,
        "pre-migrate-20290101T000000Z",
        "older-before-service-update\n",
    )?;
    let candidate = publish_real_install_candidate(&env, &fake, Some(&call_log), false)?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    let mut child = crate::fixtures::conversing::Running::spawn(
        env.instrukt_process(env.home())
            .args(["run", "--service"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );

    let mut exit_status = None;
    common::wait_until(
        "run --service completes in-service self-update handoff and exits cleanly",
        Duration::from_secs(30),
        || match child.exited() {
            Some(status) => {
                exit_status = Some(status);
                true
            }
            None => false,
        },
    );
    let status = exit_status.context("run --service did not exit after self-update handoff")?;
    assert!(
        status.success(),
        "run --service must exit cleanly (code 0) for service-manager restart, got {status}"
    );

    // Clean exit must release state/runner.lock so the restarted service can start immediately.
    let runner_lock = env.instrukt_home().join("state/runner.lock");
    let guard = LockGuard::try_acquire(&runner_lock)?;
    assert!(
        guard.is_some(),
        "state/runner.lock must be released before run --service exits"
    );
    drop(guard);

    assert_eq!(run_version(&target_bin)?, format!("instrukt {candidate}"));
    insta::assert_snapshot!(
        std::fs::read_to_string(&call_log)?.trim(),
        @"install-from-service"
    );

    let state_file = env.instrukt_home().join("state/self-update.json");
    let persisted: SelfUpdateState = serde_json::from_slice(&std::fs::read(&state_file)?)?;
    let pending = persisted
        .pending_convergence
        .context("expected persisted pending_convergence checkpoint")?;
    assert_eq!(pending.target_release, candidate);
    assert_eq!(pending.stage, ConvergenceStage::Assess);

    // While pending restart assessment, both the older and newly written snapshots stay intact.
    assert!(
        older.is_dir(),
        "older snapshot must remain while Assess is pending"
    );
    let created = backups_root.join("pre-migrate-20300101T120000Z");
    assert!(
        std::fs::read_to_string(created.join("instrukt.yaml"))?.starts_with("schema_version: 17\n")
    );

    let standing = status_json(&env)?;
    assert_eq!(
        standing["self_update"]["standing"],
        UpdateStandingStatus::Pending.as_str()
    );
    assert_eq!(
        standing["self_update"]["assessment"],
        UpdateAssessment::Pending.as_str()
    );
    Ok(())
}

/// Rule 5 wiring smoke test: after the service manager restarts `instrukt run --service`
/// on the new binary, startup completes `pending_convergence { stage: "assess" }`
/// by running `install --check` without re-invoking `install` or self-stopping,
/// and retires strictly older recovery copies only after healthy settlement.
#[test]
fn service_runner_post_restart_assessment_wiring_clears_pending_and_stays_running() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;
    let service_log = env.path("service-assess.log");
    std::fs::write(
        &target_bin,
        stub_binary(instrukt_core::BUILD_VERSION, &service_log),
    )?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;

    let real_now = jiff::Timestamp::now();
    let installed_at = real_now - jiff::SignedDuration::from_secs(30);
    let assess_now = real_now + jiff::SignedDuration::from_secs(30);
    let older_ts = real_now - jiff::SignedDuration::from_secs(3600);
    let backups_root = env.instrukt_home().join("backups");
    let older = seed_private_snapshot(
        &backups_root,
        &format!("pre-migrate-{}", older_ts.strftime("%Y%m%dT%H%M%SZ")),
        "older-pre-restart\n",
    )?;
    let current = seed_private_snapshot(
        &backups_root,
        &format!("pre-migrate-{}", real_now.strftime("%Y%m%dT%H%M%SZ")),
        "current-post-restart\n",
    )?;
    let operator_file = backups_root.join("operator-keep.txt");
    std::fs::write(&operator_file, b"keep-restart-operator\n")?;

    let state_dir = env.instrukt_home().join("state");
    std::fs::create_dir_all(&state_dir)?;
    let state_file = state_dir.join("self-update.json");
    std::fs::write(
        &state_file,
        serde_json::json!({
            "schema_version": 1,
            "etag_channel": "stable",
            "etag_api_url": fake.url(),
            "next_poll_at": (assess_now + jiff::SignedDuration::from_secs(3600)).to_string(),
            "last_checked_at": installed_at.to_string(),
            "assessment": "pending",
            "pending_convergence": {
                "target_release": instrukt_core::BUILD_VERSION,
                "installed_at": installed_at.to_string(),
                "stage": "assess"
            }
        })
        .to_string(),
    )?;

    env.set_env("INSTRUKT_NOW", &assess_now.to_string());
    let mut child = crate::fixtures::conversing::Running::spawn(
        env.instrukt_process(env.home())
            .args(["run", "--service"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );

    common::wait_until(
        "run --service completes pending post-restart assessment and retires older snapshot",
        Duration::from_secs(30),
        || {
            let healthy = std::fs::read(&state_file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|v| {
                    v["pending_convergence"].is_null()
                        && v["assessment"] == UpdateAssessment::Healthy.as_str()
                        && v["assessed_release"] == instrukt_core::BUILD_VERSION
                });
            healthy && !older.exists()
        },
    );

    assert!(
        child.exited().is_none(),
        "run --service exited unexpectedly after post-restart assessment"
    );
    drop(child);

    assert_eq!(
        std::fs::read_to_string(current.join("instrukt.yaml"))?,
        "current-post-restart\n"
    );
    assert_eq!(std::fs::read(&operator_file)?, b"keep-restart-operator\n");
    insta::assert_snapshot!(
        std::fs::read_to_string(&service_log)?.trim(),
        @"install-check"
    );
    Ok(())
}

/// Focused integration check: while a `converge` failure stands, each due pass
/// re-runs the read-only binary assessment across `UpToDate` polls without
/// repeating `runner.notify` or clearing `notified_failure_episode`, and clears
/// the failure only once assessment returns healthy.
#[test]
fn due_pass_reassesses_converge_failure_without_re_notifying_and_clears_when_healthy() -> Result<()>
{
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let (notify_log, notify_script) = write_notify_script(&env)?;

    let target_bin = configure_machine(
        &mut env,
        &fake,
        ReleaseChannel::Stable,
        Some(&notify_script),
    )?;
    let active = instrukt_core::BUILD_VERSION;
    let dummy_log = env.path("unused.log");
    let (archive_name, archive_bytes, archive_sha) =
        build_release_archive(active, &stub_binary(active, &dummy_log))?;
    publish_release(
        &fake,
        &format!("v{active}"),
        archive_name.clone(),
        archive_bytes,
        format!("{archive_sha}  {archive_name}\n"),
        Some("2030-01-01T10:00:00Z"),
    )?;
    let healthy_flag = env.path("healthy");
    std::fs::write(
        &target_bin,
        format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then\n\
               printf 'instrukt {active}\\n'\n\
               exit 0\n\
             fi\n\
             if [ \"${{1:-}}\" = \"install\" ] && [ \"${{2:-}}\" = \"--check\" ]; then\n\
               if [ -f \"{flag}\" ]; then\n\
                 exit 0\n\
               fi\n\
               printf 'service unhealthy\\n' >&2\n\
               exit 1\n\
             fi\n\
             exit 1\n",
            flag = found_by_program(&healthy_flag)
        ),
    )?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;

    let state_dir = env.instrukt_home().join("state");
    std::fs::create_dir_all(&state_dir)?;
    let state_file = state_dir.join("self-update.json");
    std::fs::write(
        &state_file,
        serde_json::json!({
            "schema_version": 1,
            "last_outcome": "failed",
            "failure_stage": "converge",
            "last_error": "earlier convergence error",
            "notified_failure_episode": format!("converge:{active}"),
            "assessment": "unhealthy"
        })
        .to_string(),
    )?;

    // First due pass: install --check fails -> stays failed/converge across UpToDate, zero new notify.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    let after_unhealthy = status_json(&env)?;
    assert_eq!(
        after_unhealthy["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        after_unhealthy["self_update"]["failure_stage"],
        UpdateFailureStage::Converge.as_str()
    );
    assert!(
        !notify_log.exists(),
        "unhealthy re-assessment must not re-notify"
    );

    // Operator repairs installation -> healthy flag appears -> next due pass clears failure.
    std::fs::write(&healthy_flag, "ok")?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:10:00Z");
    env.run(env.home(), ["tick"]).success();

    let after_healthy = status_json(&env)?;
    assert_eq!(
        after_healthy["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert!(after_healthy["self_update"]["failure_stage"].is_null());
    assert_eq!(
        after_healthy["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );
    assert_eq!(after_healthy["self_update"]["assessed_release"], active);

    let persisted: SelfUpdateState = serde_json::from_slice(&std::fs::read(&state_file)?)?;
    assert_eq!(
        persisted.notified_failure_episode.as_deref(),
        Some(format!("converge:{active}").as_str())
    );
    Ok(())
}

/// Focused integration check: when post-update convergence runs the real
/// `instrukt install` against a home with unmet prerequisites, local update
/// standing records the unmet findings rather than only the stderr closing
/// line.
#[test]
fn converge_failure_records_real_install_unmet_findings_in_standing() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let install_dir = env.path("install-bin");
    std::fs::create_dir_all(&install_dir)?;
    env.set_env(
        "INSTRUKT_INSTALL_DIR",
        install_dir.to_str().context("install dir utf-8")?,
    );

    let recipient = age::x25519::Identity::generate().to_public().to_string();
    std::fs::create_dir_all(env.instrukt_home())?;
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        [
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}"),
            format!("channel: {}", ReleaseChannel::Stable.as_str()),
            "modules:".to_owned(),
            "  history: false".to_owned(),
            "github:".to_owned(),
            format!("  api_url: {}", fake.url()),
            "runner:".to_owned(),
            "  purge_finished_after: 90d".to_owned(),
            "backup:".to_owned(),
            "  endpoint: https://s3.example.test".to_owned(),
            "  region: auto".to_owned(),
            "  bucket: bkt".to_owned(),
            "  access_key_id: ${BK_KEY}".to_owned(),
            "  secret_access_key: ${BK_SECRET}".to_owned(),
            format!("  age_recipient: {recipient}"),
            "  time: '04:15'".to_owned(),
            String::new(),
        ]
        .join("\n"),
    )?;

    let backups_root = env.instrukt_home().join("backups");
    let older = seed_private_snapshot(
        &backups_root,
        "pre-migrate-20290101T000000Z",
        "older-before-converge-failure\n",
    )?;
    // Delegate `install` directly to the real candidate `instrukt` binary so
    // the runner parses the exact stdout/stderr produced by `instrukt install`.
    let _candidate = publish_real_install_candidate(&env, &fake, None, false)?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    assert!(older.is_dir(), "converge failure must keep older backup");
    assert!(
        std::fs::read_to_string(backups_root.join("pre-migrate-20300101T120000Z/instrukt.yaml"))?
            .starts_with("schema_version: 17\n")
    );

    let standing = status_json(&env)?;
    assert_eq!(
        standing["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        standing["self_update"]["failure_stage"],
        UpdateFailureStage::Converge.as_str()
    );
    assert_eq!(
        standing["self_update"]["assessment"],
        UpdateAssessment::Unhealthy.as_str()
    );
    let last_error = standing["self_update"]["last_error"]
        .as_str()
        .context("expected last_error in self_update standing")?;
    insta::assert_snapshot!(
        last_error,
        @"post-update `instrukt install` failed: backup timer: `backup.access_key_id`: `${BK_KEY}` machine-local secrets.env: missing or unreadable file; store it with `instrukt secrets set BK_KEY`; daily home backup timer is withheld without withdrawing any existing timer; backup timer: `backup.secret_access_key`: `${BK_SECRET}` machine-local secrets.env: missing or unreadable file; store it with `instrukt secrets set BK_SECRET`; daily home backup timer is withheld without withdrawing any existing timer"
    );
    Ok(())
}

fn main_ci(fake: &FakeGitHub, tip: &str, result: &str) -> Result<()> {
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/actions/workflows/ci.yml/runs?branch=main&event=push&head_sha={tip}&per_page=10"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({
                "total_count": 1,
                "workflow_runs": [{
                    "id": 42, "run_attempt": 1,
                    "repository": {"full_name": RELEASE_REPOSITORY},
                    "head_repository": {"full_name": RELEASE_REPOSITORY},
                    "head_branch": "main", "head_sha": tip, "event": "push",
                    "status": "completed", "conclusion": result
                }]
            }),
        },
    )?;
    Ok(())
}

fn publish_edge_release(
    fake: &FakeGitHub,
    version: &str,
    sha12: &str,
    stub_script: &str,
    updated_at: &str,
) -> Result<()> {
    let file_version = format!("{version}-edge.{sha12}");
    let (archive_name, archive_bytes, sha256) = build_release_archive(&file_version, stub_script)?;
    fake.set_release(
        RELEASE_REPOSITORY,
        ReleaseSeed {
            tag_name: "edge".to_owned(),
            draft: false,
            prerelease: true,
            assets: vec![
                ReleaseAssetSeed {
                    name: "SHA256SUMS".into(),
                    bytes: format!("{sha256}  {archive_name}\n").into_bytes(),
                    content_type: "text/plain; charset=utf-8",
                    updated_at: Some(updated_at.to_owned()),
                },
                ReleaseAssetSeed {
                    name: archive_name,
                    bytes: archive_bytes,
                    content_type: "application/octet-stream",
                    updated_at: Some(updated_at.to_owned()),
                },
            ],
        },
    )?;
    Ok(())
}

fn wait_for_self_update_idle(env: &TestEnv, bound: Duration) {
    let lock_path = env.instrukt_home().join("state/self-update.lock");
    common::wait_until("self-update worker releases lock", bound, || {
        LockGuard::try_acquire(&lock_path).ok().flatten().is_some()
    });
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU5
#[test]
fn canonical_main_installs_and_assesses_without_changing_checkout() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    // Baseline commit A is published on edge and installed at target_bin.
    let sha_a = fixture.author.head();
    install_edge_baseline(&env, &fake, &target_bin, &sha_a[..12], "baseline-calls.log")?;

    // Advance canonical `main` to commit B with an observable child barrier.
    let barrier_entered = env.path("barrier-entered");
    let barrier_release = env.path("barrier-release");
    let sha_b = fixture.commit_package(
        "0.1.0",
        "canonical",
        Some((&barrier_entered, &barrier_release)),
        "advance canonical main to B",
    )?;

    main_ci(&fake, &sha_b, "success")?;
    // Dirty the adopted checkout on a feature branch with broken marker and staged + unstaged edits.
    let adopted = fixture.adopted()?;
    adopted.git(["checkout", "-q", "-b", "feature/dirty-work"]);
    std::fs::write(adopted.path().join("marker.txt"), "developer-dirty\n")?;
    std::fs::write(adopted.path().join("staged.txt"), "staged-content\n")?;
    adopted.git(["add", "staged.txt"]);
    std::fs::write(adopted.path().join("untracked.txt"), "untracked-content\n")?;
    let branch_before = adopted.git(["rev-parse", "--abbrev-ref", "HEAD"]);
    let status_before = adopted.git(["status", "--porcelain=v1"]);
    let marker_before = std::fs::read_to_string(adopted.path().join("marker.txt"))?;

    // First due tick hands off the update pass to the finite worker and exits
    // while the worker is still blocked at the build barrier.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "local build worker enters compilation barrier",
        Duration::from_secs(60),
        || barrier_entered.exists(),
    );

    // Second wake one minute later advances last_wakeup without starting a
    // second acquisition while the worker holds self-update.lock.
    let git_calls_during_barrier = fixture.remote_git_calls()?.len();
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:01:00Z");
    env.run(env.home(), ["tick"]).success();
    let ticks_out = env.run(env.home(), ["ticks", "status", "--json"]).success();
    let ticks_json: serde_json::Value = serde_json::from_slice(&ticks_out.get_output().stdout)?;
    assert_eq!(ticks_json["last_wakeup"], "2030-01-01T12:01:00Z");
    assert_eq!(
        fixture.remote_git_calls()?.len(),
        git_calls_during_barrier,
        "busy wake must not start a second remote git acquisition"
    );

    // Release the barrier and wait for the worker to build, swap, converge, and assess.
    std::fs::write(&barrier_release, "go\n")?;
    let expected_identity = format!("0.1.0+local.{sha_b}");
    common::wait_until(
        "local build installs and assesses healthy",
        Duration::from_secs(120),
        || {
            status_json(&env).ok().is_some_and(|st| {
                st["self_update"]["standing"] == UpdateStandingStatus::Ok.as_str()
                    && st["self_update"]["assessment"] == UpdateAssessment::Healthy.as_str()
                    && st["self_update"]["assessed_release"] == expected_identity
            })
        },
    );
    wait_for_self_update_idle(&env, Duration::from_secs(15));

    // Verify installed executable reports exact canonical local identity and convergence ran on pinned content.
    insta::assert_snapshot!(
        run_version(&target_bin)?.replace(&sha_b, "<sha_b>"),
        @"instrukt 0.1.0+local.<sha_b>"
    );
    let install_log =
        std::fs::read_to_string(env.instrukt_home().join("state/local-install-calls.log"))?;
    insta::assert_snapshot!(
        install_log.trim().replace(&sha_b, "<sha_b>"),
        @"
    install:0.1.0+local.<sha_b>:canonical
    install-check:0.1.0+local.<sha_b>:canonical
    "
    );

    // Adopted checkout's branch, index, and working files are untouched.
    assert_eq!(
        adopted.git(["rev-parse", "--abbrev-ref", "HEAD"]),
        branch_before
    );
    assert_eq!(adopted.git(["status", "--porcelain=v1"]), status_before);
    assert_eq!(
        std::fs::read_to_string(adopted.path().join("marker.txt"))?,
        marker_before
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU6
#[test]
fn local_build_survives_older_edge_then_rejoins_at_equality() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;

    // Synthetic commits: A (older edge) -> B (active local build). No adopted checkout present.
    let sha_a = "1111111111111111111111111111111111111111";
    let sha_a12 = &sha_a[..12];
    let sha_b = "2222222222222222222222222222222222222222";
    let sha_b12 = &sha_b[..12];
    let local_identity = format!("0.1.0+local.{sha_b}");
    let local_log = env.path("local-target.log");
    let local_stub = stub_binary(&local_identity, &local_log);
    std::fs::write(&target_bin, &local_stub)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;
    let local_bytes = std::fs::read(&target_bin)?;

    // Publish older edge A with a *newer* asset timestamp to prove ancestry (not timestamp) governs.
    let older_log = env.path("older-edge.log");
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_a12,
        &stub_binary(&format!("0.1.0+edge.{sha_a12}"), &older_log),
        "2030-01-05T12:00:00Z",
    )?;
    // Remote ancestry responses: main = B, compare(A...B) = ahead, compare(B...A) = behind.
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/git/ref/heads/main"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({ "object": { "sha": sha_b, "type": "commit" } }),
        },
    )?;
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/compare/{sha_a12}...{sha_b}"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({
                "status": "ahead",
                "base_commit": { "sha": sha_a },
                "ahead_by": 1,
                "behind_by": 0,
                "merge_base_commit": { "sha": sha_a }
            }),
        },
    )?;
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/compare/{sha_b}...{sha_a}"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({
                "status": "behind",
                "base_commit": { "sha": sha_b },
                "ahead_by": 0,
                "behind_by": 1,
                "merge_base_commit": { "sha": sha_a }
            }),
        },
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(
        std::fs::read(&target_bin)?,
        local_bytes,
        "older published edge must never downgrade active local build"
    );
    assert!(!older_log.exists());

    // Now published edge catches up to equal commit B: machine must rejoin published edge.
    let rejoin_identity = format!("0.1.0+edge.{sha_b12}");
    let rejoin_log = env.path("rejoin-edge.log");
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_b12,
        &stub_binary(&rejoin_identity, &rejoin_log),
        "2030-01-06T12:00:00Z",
    )?;
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/git/ref/heads/main"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({ "object": { "sha": sha_b, "type": "commit" } }),
        },
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:10:00Z");
    env.run(env.home(), ["tick"]).success();

    insta::assert_snapshot!(
        run_version(&target_bin)?.replace(sha_b12, "<sha_b12>"),
        @"instrukt 0.1.0+edge.<sha_b12>"
    );
    insta::assert_snapshot!(
        std::fs::read_to_string(&rejoin_log)?.trim(),
        @"
    install
    install-check
    "
    );
    let standing = status_json(&env)?;
    assert_eq!(
        standing["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert_eq!(
        standing["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );
    assert_eq!(standing["self_update"]["assessed_release"], rejoin_identity);
    assert_eq!(
        standing["self_update"]["active_release"],
        instrukt_core::BUILD_VERSION
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU7
#[test]
fn failed_host_build_preserves_binary_then_accepts_published_fallback() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    // Commit A is active and published on edge.
    let sha_a = fixture.author.head();
    let sha_a12 = &sha_a[..12];
    install_edge_baseline(&env, &fake, &target_bin, sha_a12, "baseline-su7.log")?;
    let original_bytes = std::fs::read(&target_bin)?;

    // Commit B (green intermediate) then Commit X (release compilation fails).
    let sha_b = fixture.commit_package("0.1.0", "canonical", None, "intermediate commit B")?;
    let sha_b12 = &sha_b[..12];
    let sha_x = fixture.commit_package("0.1.0", "broken", None, "failing commit X")?;

    main_ci(&fake, &sha_x, "success")?;
    // First due wake attempts local build of X -> real cargo build fails, old binary preserved,
    // failure visible in standing.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "failed local build surfaces install failure in standing",
        Duration::from_secs(120),
        || {
            status_json(&env).ok().is_some_and(|st| {
                st["self_update"]["standing"] == UpdateStandingStatus::Failed.as_str()
                    && st["self_update"]["failure_stage"] == UpdateFailureStage::Install.as_str()
            })
        },
    );
    wait_for_self_update_idle(&env, Duration::from_secs(15));
    assert_eq!(std::fs::read(&target_bin)?, original_bytes);
    insta::assert_snapshot!(
        run_version(&target_bin)?.replace(sha_a12, "<sha_a12>"),
        @"instrukt 0.1.0+edge.<sha_a12>"
    );

    // Second due wake on unchanged edge A (304) and same failed tip X preserves obstruction
    // without another fetch/build.
    let fetches_after_first = fixture
        .remote_git_calls()?
        .into_iter()
        .filter(|c| c == "fetch")
        .count();
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:10:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "second wake records later check timestamp",
        Duration::from_secs(30),
        || {
            status_json(&env)
                .ok()
                .is_some_and(|st| st["self_update"]["last_checked_at"] == "2030-01-01T12:10:00Z")
        },
    );
    wait_for_self_update_idle(&env, Duration::from_secs(15));
    let standing_after_second = status_json(&env)?;
    assert_eq!(
        standing_after_second["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        standing_after_second["self_update"]["failure_stage"],
        UpdateFailureStage::Install.as_str()
    );
    let fetches_after_second = fixture
        .remote_git_calls()?
        .into_iter()
        .filter(|c| c == "fetch")
        .count();
    assert_eq!(
        fetches_after_second, fetches_after_first,
        "unchanged failed tip must not trigger another fetch/build"
    );

    // Now publish intermediate edge B (newer than active A, behind failed tip X):
    // fallback installs B cleanly and clears visible failure, while keeping X suppressed!
    let fallback_identity = format!("0.1.0+edge.{sha_b12}");
    let fallback_log = env.path("fallback-su7.log");
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_b12,
        &stub_binary(&fallback_identity, &fallback_log),
        "2030-01-01T12:15:00Z",
    )?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:20:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "published fallback B installs and assesses healthy",
        Duration::from_secs(60),
        || {
            status_json(&env).ok().is_some_and(|st| {
                st["self_update"]["standing"] == UpdateStandingStatus::Ok.as_str()
                    && st["self_update"]["assessment"] == UpdateAssessment::Healthy.as_str()
                    && st["self_update"]["assessed_release"] == fallback_identity
            })
        },
    );
    wait_for_self_update_idle(&env, Duration::from_secs(15));
    insta::assert_snapshot!(
        run_version(&target_bin)?.replace(sha_b12, "<sha_b12>"),
        @"instrukt 0.1.0+edge.<sha_b12>"
    );

    // A further due wake with tip still at X must keep X suppressed without rebuilding.
    let fetches_after_fallback = fixture
        .remote_git_calls()?
        .into_iter()
        .filter(|c| c == "fetch")
        .count();
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:30:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "post-fallback wake completes",
        Duration::from_secs(30),
        || {
            status_json(&env)
                .ok()
                .is_some_and(|st| st["self_update"]["last_checked_at"] == "2030-01-01T12:30:00Z")
        },
    );
    wait_for_self_update_idle(&env, Duration::from_secs(15));
    let fetches_after_fourth = fixture
        .remote_git_calls()?
        .into_iter()
        .filter(|c| c == "fetch")
        .count();
    assert_eq!(
        fetches_after_fourth, fetches_after_fallback,
        "fallback behind failed tip X must not unlock rebuilding X"
    );
    Ok(())
}

#[test]
fn missing_pinned_toolchain_rechecks_locally_without_refetching_canonical_main() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    // Commit A is active and published on edge.
    let sha_a = fixture.author.head();
    install_edge_baseline(&env, &fake, &target_bin, &sha_a[..12], "baseline-pin.log")?;

    // Commit B pins a toolchain file on canonical main.
    fixture
        .author
        .write("rust-toolchain.toml", "[toolchain]\nchannel = \"1.99.1\"\n");
    let sha_b = fixture.commit_package("0.1.0", "canonical", None, "pin rust toolchain")?;

    main_ci(&fake, &sha_b, "success")?;
    // Wrap fixture-bin/rustc so it refuses ./rust-toolchain.toml until the sentinel exists.
    let fixture_bin = env.path("fixture-bin");
    let rustc_link = fixture_bin.join("rustc");
    let real_rustc = std::fs::canonicalize(&rustc_link)?;
    let pin_installed = env.path("pinned-toolchain-installed");
    std::fs::remove_file(&rustc_link)?;
    std::fs::write(
        &rustc_link,
        format!(
            "#!/bin/sh\n\
             if [ -f ./rust-toolchain.toml ] && [ ! -f '{sentinel}' ]; then\n\
               echo \"error: toolchain '1.99.1' is not installed (auto-install is disabled)\" >&2\n\
               exit 1\n\
             fi\n\
             exec '{real_rustc}' \"$@\"\n",
            sentinel = pin_installed.display(),
            real_rustc = real_rustc.display(),
        ),
    )?;
    std::fs::set_permissions(&rustc_link, std::fs::Permissions::from_mode(0o755))?;

    // Pass 1: fetches canonical main once, records pinned-toolchain Preflight refusal.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    let st1 = status_json(&env)?;
    assert_eq!(
        st1["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        st1["self_update"]["failure_stage"],
        UpdateFailureStage::Install.as_str()
    );
    let ev_out = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let ev_st1: serde_json::Value = serde_json::from_slice(&ev_out.get_output().stdout)?;
    insta::assert_snapshot!(
        ev_st1["self_update"]["repair_door"].as_str().unwrap_or(""),
        @"inspect `last_error`; the previous binary remains intact, newer published releases remain eligible as fallback, and a changed canonical main revision or resolved condition retries on a later due pass"
    );
    let fetches_after_pass1 = fixture
        .remote_git_calls()?
        .into_iter()
        .filter(|c| c == "fetch")
        .count();
    assert_eq!(fetches_after_pass1, 1);

    // Pass 2: unchanged canonical tip while pinned toolchain is still missing.
    // Must recheck locally with ZERO new canonical fetches.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:10:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    let fetches_after_pass2 = fixture
        .remote_git_calls()?
        .into_iter()
        .filter(|c| c == "fetch")
        .count();
    assert_eq!(
        fetches_after_pass2, 1,
        "standing pinned-toolchain preflight refusal must not re-fetch canonical main"
    );
    let st2 = status_json(&env)?;
    assert_eq!(
        st2["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );

    main_ci(&fake, &sha_b, "success")?;
    // Pass 3: host installs the pinned toolchain; local recheck clears refusal and builds B.
    std::fs::write(&pin_installed, b"installed\n")?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:20:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    let st3 = status_json(&env)?;
    assert_eq!(
        st3["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert_eq!(
        st3["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );
    insta::assert_snapshot!(
        run_version(&target_bin)?.replace(&sha_b, "<sha_b>"),
        @"instrukt 0.1.0+local.<sha_b>"
    );
    Ok(())
}

#[test]
fn diverged_stable_tag_preserves_active_binary_without_building() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    // Create a diverged branch commit and point annotated tag v0.2.0 at it, while
    // advancing main independently at 0.2.0 so active v0.2.0 and canonical main are Unrelated.
    let sha_a = fixture.author.head();
    let sha_a12 = &sha_a[..12];
    fixture.author.git(["checkout", "-q", "-b", "side-release"]);
    fixture.author.write("side.txt", "diverged\n");
    fixture.author.commit("diverged stable release");
    fixture
        .author
        .git(["tag", "-a", "v0.2.0", "-m", "diverged v0.2.0"]);
    fixture
        .author
        .git(["push", "-q", "origin", "refs/tags/v0.2.0"]);
    fixture.author.git(["checkout", "-q", "main"]);
    let sha_b = fixture.commit_package("0.2.0", "canonical", None, "advance main")?;

    main_ci(&fake, &sha_b, "success")?;
    let active_log = env.path("active-diverged-tag.log");
    let active_stub = stub_binary("0.2.0", &active_log);
    std::fs::write(&target_bin, &active_stub)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_a12,
        &stub_binary(&format!("0.1.0+edge.{sha_a12}"), &active_log),
        "2030-01-01T11:00:00Z",
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    insta::assert_snapshot!(run_version(&target_bin)?, @"instrukt 0.2.0");
    Ok(())
}

#[test]
fn unknown_local_commit_preserves_active_binary_without_downgrading() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    let sha_a = fixture.author.head();
    let sha_a12 = &sha_a[..12];
    main_ci(&fake, &sha_a, "success")?;
    let unknown_sha = "0".repeat(40);
    let active_identity = format!("0.1.0+local.{unknown_sha}");
    let active_log = env.path("active-unknown-local.log");
    let active_stub = stub_binary(&active_identity, &active_log);
    std::fs::write(&target_bin, &active_stub)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_a12,
        &active_stub,
        "2030-01-01T11:00:00Z",
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    insta::assert_snapshot!(
        run_version(&target_bin)?.replace(&unknown_sha, "<unknown_sha>"),
        @"instrukt 0.1.0+local.<unknown_sha>"
    );
    Ok(())
}

#[test]
fn unrelated_registered_checkout_stays_on_published_updates() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, false)?;

    // Register a repo with matching slug but unrelated GitHub repository and valid hooks.
    let other = env.git_repo("other-repo");
    other.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: instrukt\ngithub:\n  repository: OtherOrg/instrukt\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    other.commit("seed other repo");
    env.run(other.path(), ["init"]).success();
    env.run(other.path(), ["sync"]).success();

    let sha_a = fixture.author.head();
    install_edge_baseline(
        &env,
        &fake,
        &target_bin,
        &sha_a[..12],
        "baseline-other-repo.log",
    )?;
    let _sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main")?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert!(
        fixture.remote_git_calls()?.is_empty(),
        "unrelated registered repository must stay published-only with zero canonical git calls"
    );
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU8
#[test]
fn missing_pre_push_hook_surfaces_local_obstruction_keeps_fallback_and_recovers_after_install()
-> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;
    let adopted = fixture.adopted()?;

    // Enable `modules.todos: true` so `pre-push` is required, and point
    // `core.hooksPath` at a committed `.githooks/` directory holding the five
    // non-pre-push hook files while omitting `pre-push` (reproducing the real
    // edge-channel incident).
    adopted.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: instrukt\nmodules:\n  todos: true\ngithub:\n  repository: {RELEASE_REPOSITORY}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    let githooks = adopted.path().join(".githooks");
    std::fs::create_dir_all(&githooks)?;
    for hook in [
        "pre-commit",
        "post-commit",
        "post-merge",
        "post-rewrite",
        "post-checkout",
    ] {
        let path = githooks.join(hook);
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\n# >>> instrukt >>>\ninstrukt_rc=$?\ninstrukt hooks run {hook} \"$@\" || true\n(exit \"$instrukt_rc\") && true\n# <<< instrukt <<<\n"
            ),
        )?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    }
    adopted.commit("enable todos and commit five tracked hooks without pre-push");
    adopted.git(["config", "core.hooksPath", ".githooks"]);
    assert!(
        adopted
            .git(["status", "--porcelain=v1", "--untracked-files=all"])
            .trim()
            .is_empty(),
        "adopted checkout must start clean"
    );

    let sha_a = fixture.author.head();
    install_edge_baseline(
        &env,
        &fake,
        &target_bin,
        &sha_a[..12],
        "baseline-uc-su8.log",
    )?;
    let sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main to B")?;
    let sha_b12 = &sha_b[..12];

    // Pass 1: missing `pre-push` must NOT be silently treated as checkout-less.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert!(
        fixture.remote_git_calls()?.is_empty(),
        "hook-blocked checkout must make zero canonical git calls"
    );
    assert!(
        adopted
            .git(["status", "--porcelain=v1", "--untracked-files=all"])
            .trim()
            .is_empty(),
        "self-update must leave checkout working tree untouched"
    );
    let st1 = status_json(&env)?;
    assert_eq!(
        st1["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        st1["self_update"]["failure_stage"],
        UpdateFailureStage::Install.as_str()
    );
    let err1 = st1["self_update"]["last_error"]
        .as_str()
        .context("expected last_error for missing pre-push hook")?;
    assert!(err1.contains("pre-push: absent"), "got: {err1}");
    assert!(err1.contains("instrukt hooks install"), "got: {err1}");
    assert!(err1.contains("core.hooksPath"), "got: {err1}");
    let events_out = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let events_status: serde_json::Value = serde_json::from_slice(&events_out.get_output().stdout)?;
    assert!(
        events_status["self_update"]["repair_door"]
            .as_str()
            .is_some(),
        "events status must surface a repair_door for the hook obstruction"
    );

    // Pass 2: newer published edge release still installs cleanly as fallback
    // while `pre-push` remains missing.
    let fallback_log = env.path("fallback-uc-su8.log");
    let fallback_stub = stub_binary(&format!("0.1.0+edge.{sha_b12}"), &fallback_log);
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_b12,
        &fallback_stub,
        "2030-01-01T12:10:00Z",
    )?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:15:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert_eq!(
        run_version(&target_bin)?,
        format!("instrukt 0.1.0+edge.{sha_b12}")
    );
    assert!(
        fixture.remote_git_calls()?.is_empty(),
        "published fallback while hooks remain missing must make zero canonical git calls"
    );

    // Pass 3: restore `pre-push` via `instrukt hooks install` and advance canonical
    // main to C; the next due pass admits the checkout, builds C locally, and clears
    // the obstruction.
    env.run(adopted.path(), ["hooks", "install"]).success();
    let sha_c = fixture.commit_package("0.1.0", "canonical", None, "advance main to C")?;
    main_ci(&fake, &sha_c, "success")?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:30:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert_eq!(
        run_version(&target_bin)?,
        format!("instrukt 0.1.0+local.{sha_c}")
    );
    let st3 = status_json(&env)?;
    assert_eq!(
        st3["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert_eq!(
        st3["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );
    assert!(st3["self_update"]["failure_stage"].is_null());
    assert!(st3["self_update"]["last_error"].is_null());
    Ok(())
}

#[test]
fn canonical_checkout_without_hooks_surfaces_obstruction_with_rust_and_stays_ok_without_rust()
-> Result<()> {
    // Part 1: host WITH Rust toolchain surfaces missing hooks as a local install
    // obstruction while making zero canonical git calls.
    {
        let mut env = TestEnv::new();
        let fake = crate::common::github::start();
        let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
        let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

        let hooks_dir = fixture.adopted()?.path().join(".git/hooks");
        std::fs::remove_dir_all(&hooks_dir)?;

        let sha_a = fixture.author.head();
        install_edge_baseline(
            &env,
            &fake,
            &target_bin,
            &sha_a[..12],
            "baseline-no-hooks.log",
        )?;
        let _sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main")?;

        env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
        env.run(env.home(), ["tick", "--self-update"]).success();
        assert!(
            fixture.remote_git_calls()?.is_empty(),
            "canonical checkout missing hooks must make zero canonical git calls"
        );
        let st = status_json(&env)?;
        assert_eq!(
            st["self_update"]["standing"],
            UpdateStandingStatus::Failed.as_str()
        );
        assert_eq!(
            st["self_update"]["failure_stage"],
            UpdateFailureStage::Install.as_str()
        );
        let err = st["self_update"]["last_error"]
            .as_str()
            .context("expected last_error for missing hooks")?;
        assert!(err.contains("instrukt hooks install"), "got: {err}");
    }

    // Part 2: host WITHOUT a Rust toolchain stays cleanly published-only (standing Ok)
    // even when its registered checkout is missing hooks.
    {
        let mut env = TestEnv::new();
        let fake = crate::common::github::start();
        let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
        let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

        let hooks_dir = fixture.adopted()?.path().join(".git/hooks");
        std::fs::remove_dir_all(&hooks_dir)?;

        let no_rust_bin = env.path("no-rust-bin");
        std::fs::create_dir_all(&no_rust_bin)?;
        std::os::unix::fs::symlink(env.path("fixture-bin").join("git"), no_rust_bin.join("git"))?;
        env.set_env("PATH", no_rust_bin.to_str().context("no_rust_bin utf-8")?);

        let sha_a = fixture.author.head();
        install_edge_baseline(
            &env,
            &fake,
            &target_bin,
            &sha_a[..12],
            "baseline-no-hooks-no-rust.log",
        )?;
        let _sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main")?;

        env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
        env.run(env.home(), ["tick", "--self-update"]).success();
        assert!(
            fixture.remote_git_calls()?.is_empty(),
            "Rust-less host missing hooks must make zero canonical git calls"
        );
        let st = status_json(&env)?;
        assert_eq!(
            st["self_update"]["standing"],
            UpdateStandingStatus::Ok.as_str()
        );
        assert!(st["self_update"]["failure_stage"].is_null());
    }
    Ok(())
}

#[test]
fn eligible_matching_checkout_wins_over_hook_blocked_sibling() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    // Break hooks on the first registered checkout (`instrukt`), then register a
    // second matching `InstruktAI/instrukt` checkout (`instrukt-second`) with
    // current executable hooks.
    std::fs::remove_dir_all(fixture.adopted()?.path().join(".git/hooks"))?;

    let second = env.clone_repo(&fixture.bare_remote, "adopted-checkout-second");
    second.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: instrukt-second\nmodules:\n  todos: false\ngithub:\n  repository: {RELEASE_REPOSITORY}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    second.commit("configure second matching checkout");
    env.run(second.path(), ["init"]).success();
    env.run(second.path(), ["sync"]).success();

    let sha_a = fixture.author.head();
    install_edge_baseline(&env, &fake, &target_bin, &sha_a[..12], "baseline-multi.log")?;
    let sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main for multi")?;
    main_ci(&fake, &sha_b, "success")?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert_eq!(
        run_version(&target_bin)?,
        format!("instrukt 0.1.0+local.{sha_b}")
    );
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    Ok(())
}

#[test]
fn removed_adopted_checkout_loses_local_eligibility_cleanly() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    std::fs::remove_dir_all(fixture.adopted()?.path())?;

    let sha_a = fixture.author.head();
    install_edge_baseline(
        &env,
        &fake,
        &target_bin,
        &sha_a[..12],
        "baseline-removed-checkout.log",
    )?;
    let _sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main")?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert!(
        fixture.remote_git_calls()?.is_empty(),
        "removed checkout must stay published-only with zero canonical git calls"
    );
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    Ok(())
}

#[test]
fn missing_rust_toolchain_stays_on_published_updates_without_install_failure() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    // Restrict PATH to a directory with `git` only so no Rust toolchain is present.
    let no_rust_bin = env.path("no-rust-bin");
    std::fs::create_dir_all(&no_rust_bin)?;
    std::os::unix::fs::symlink(env.path("fixture-bin").join("git"), no_rust_bin.join("git"))?;
    env.set_env("PATH", no_rust_bin.to_str().context("no_rust_bin utf-8")?);

    let sha_a = fixture.author.head();
    install_edge_baseline(
        &env,
        &fake,
        &target_bin,
        &sha_a[..12],
        "baseline-no-rust.log",
    )?;
    let _sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main")?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert!(
        fixture.remote_git_calls()?.is_empty(),
        "host without Rust toolchain must stay published-only with zero canonical git calls"
    );
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    Ok(())
}

fn local_ci_candidate(
    env: &mut TestEnv,
    fake: &FakeGitHub,
) -> Result<(checkout::CheckoutFixture, PathBuf, String)> {
    let target_bin = configure_machine(env, fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(env, true)?;

    let sha_a = fixture.author.head();
    install_edge_baseline(env, fake, &target_bin, &sha_a[..12], "baseline-ci.log")?;
    let sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main")?;
    Ok((fixture, target_bin, sha_b))
}

#[test]
fn push_after_ci_check_cannot_inherit_the_previous_tips_success() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let (fixture, target_bin, sha_b) = local_ci_candidate(&mut env, &fake)?;
    let original = std::fs::read(&target_bin)?;
    let sha_c = fixture.commit_package("0.1.0", "canonical", None, "advance again before fetch")?;
    fixture.advertise_once(&sha_b)?;
    main_ci(&fake, &sha_b, "success")?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert_eq!(fixture.remote_git_calls()?, ["ls-remote", "fetch"]);
    assert_eq!(std::fs::read(&target_bin)?, original);

    main_ci(&fake, &sha_c, "success")?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:10:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert_eq!(
        run_version(&target_bin)?,
        format!("instrukt 0.1.0+local.{sha_c}")
    );
    Ok(())
}

#[test]
fn failed_linux_ci_defers_build_until_the_same_commit_passes() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let (fixture, target_bin, sha_b) = local_ci_candidate(&mut env, &fake)?;
    let baseline_stub = std::fs::read_to_string(&target_bin)?;

    // An invalid response needs operator attention, but must not suppress a retry.
    fake.respond_once(
        "GET",
        "/actions/workflows/ci.yml/runs",
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({"workflow_runs": "invalid"}),
        },
    )?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T11:50:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    let status = status_json(&env)?;
    assert_eq!(
        status["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert!(
        status["self_update"]["last_error"]
            .as_str()
            .is_some_and(|s| s.contains("Linux CI"))
    );

    main_ci(&fake, &sha_b, "failure")?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert_eq!(std::fs::read_to_string(&target_bin)?, baseline_stub);
    assert!(
        !fixture
            .remote_git_calls()?
            .iter()
            .any(|call| call == "fetch")
    );
    assert_eq!(
        status_json(&env)?["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );

    main_ci(&fake, &sha_b, "success")?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:10:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert_eq!(
        run_version(&target_bin)?,
        format!("instrukt 0.1.0+local.{sha_b}")
    );
    Ok(())
}

/// Unbound owner-interaction check: when real child `install` succeeds under
/// self-update but post-install assessment fails, neither child nor parent
/// retires the superseded recovery copy.
#[test]
fn self_update_preserves_older_and_new_backups_when_assessment_fails() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let _target_bin = configure_real_install_machine(&mut env, &fake)?;
    let backups_root = env.instrukt_home().join("backups");
    let older = seed_private_snapshot(
        &backups_root,
        "pre-migrate-20290101T000000Z",
        "older-assessment-fail\n",
    )?;
    let _candidate = publish_real_install_candidate(&env, &fake, None, true)?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    assert_eq!(
        std::fs::read_to_string(older.join("instrukt.yaml"))?,
        "older-assessment-fail\n"
    );
    assert!(
        std::fs::read_to_string(backups_root.join("pre-migrate-20300101T120000Z/instrukt.yaml"))?
            .starts_with("schema_version: 17\n")
    );
    let standing = status_json(&env)?;
    assert_eq!(
        standing["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        standing["self_update"]["failure_stage"],
        UpdateFailureStage::Assessment.as_str()
    );
    assert_eq!(
        standing["self_update"]["assessment"],
        UpdateAssessment::Unhealthy.as_str()
    );
    Ok(())
}

/// Unbound owner-interaction check: after real child `install` and real
/// post-install assessment both succeed, self-update retires strictly older
/// snapshots while preserving the new recovery copy and operator files.
#[test]
fn self_update_retires_older_backup_after_healthy_assessment() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let _target_bin = configure_real_install_machine(&mut env, &fake)?;
    let backups_root = env.instrukt_home().join("backups");
    let older = seed_private_snapshot(
        &backups_root,
        "pre-migrate-20290101T000000Z",
        "older-assessment-pass\n",
    )?;
    let operator_file = backups_root.join("operator-keep.txt");
    std::fs::write(&operator_file, b"keep-inline-operator\n")?;
    let candidate = publish_real_install_candidate(&env, &fake, None, false)?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    assert!(!older.exists(), "superseded older backup must be retired");
    assert!(
        std::fs::read_to_string(backups_root.join("pre-migrate-20300101T120000Z/instrukt.yaml"))?
            .starts_with("schema_version: 17\n")
    );
    assert_eq!(std::fs::read(&operator_file)?, b"keep-inline-operator\n");
    let standing = status_json(&env)?;
    assert_eq!(
        standing["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert_eq!(
        standing["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );
    assert_eq!(standing["self_update"]["assessed_release"], candidate);
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU9
#[test]
fn stable_self_update_skips_releases_without_host_target_until_they_join() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;
    let call_log = env.path("install-calls.log");

    let (maj, min, pat) = parse_pkg_semver()?;
    let v1 = format!("{maj}.{min}.{}", pat + 1);
    let v2 = format!("{maj}.{min}.{}", pat + 2);
    let v_break = next_breaking_version()?;
    let other_target = "other-platform-gnu";

    // v1 carries the host target; newer compatible v2 and breaking v_break carry only another platform.
    let (v1_name, v1_bytes, v1_sha) = build_release_archive(&v1, &stub_binary(&v1, &call_log))?;
    publish_release(
        &fake,
        &format!("v{v1}"),
        v1_name.clone(),
        v1_bytes,
        format!("{v1_sha}  {v1_name}\n"),
        Some("2030-01-01T10:00:00Z"),
    )?;
    let v2_other = format!("instrukt-v{v2}-{other_target}.tar.gz");
    publish_release(
        &fake,
        &format!("v{v2}"),
        v2_other.clone(),
        b"other-target-v2".to_vec(),
        format!("{}  {v2_other}\n", "a".repeat(64)),
        Some("2030-01-01T10:30:00Z"),
    )?;
    let break_other = format!("instrukt-v{v_break}-{other_target}.tar.gz");
    publish_release(
        &fake,
        &format!("v{v_break}"),
        break_other.clone(),
        b"other-target-break".to_vec(),
        format!("{}  {break_other}\n", "b".repeat(64)),
        Some("2030-01-01T10:45:00Z"),
    )?;

    // First due poll installs v1 without failing or prematurely holding v_break.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(run_version(&target_bin)?, format!("instrukt {v1}"));
    let st1 = status_json(&env)?;
    assert_eq!(
        st1["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert!(
        st1["self_update"]["held_release"].is_null(),
        "breaking release without host target must not be held yet: {st1}"
    );

    // Later, v2 and v_break gain verified host-target assets; next due poll installs v2 and holds v_break.
    let (v2_name, v2_bytes, v2_sha) = build_release_archive(&v2, &stub_binary(&v2, &call_log))?;
    publish_release(
        &fake,
        &format!("v{v2}"),
        v2_name.clone(),
        v2_bytes,
        format!("{v2_sha}  {v2_name}\n"),
        Some("2030-01-01T13:00:00Z"),
    )?;
    let (vb_name, vb_bytes, vb_sha) =
        build_release_archive(&v_break, &stub_binary(&v_break, &call_log))?;
    publish_release(
        &fake,
        &format!("v{v_break}"),
        vb_name.clone(),
        vb_bytes,
        format!("{vb_sha}  {vb_name}\n"),
        Some("2030-01-01T13:05:00Z"),
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T14:00:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(run_version(&target_bin)?, format!("instrukt {v2}"));
    let st2 = status_json(&env)?;
    assert_eq!(
        st2["self_update"]["standing"],
        UpdateStandingStatus::Held.as_str()
    );
    assert_eq!(st2["self_update"]["held_release"]["version"], v_break);
    Ok(())
}

#[test]
fn stable_self_update_paginates_releases_beyond_first_page_and_withholds_page1_etag() -> Result<()>
{
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;
    let call_log = env.path("install-calls.log");

    let candidate = next_patch_version()?;
    let tag = format!("v{candidate}");
    let (archive_name, archive_bytes, sha256) =
        build_release_archive(&candidate, &stub_binary(&candidate, &call_log))?;
    // Seed the real asset endpoints in FakeGitHub so asset downloads succeed once page 2 selects v{candidate}.
    publish_release(
        &fake,
        &tag,
        archive_name.clone(),
        archive_bytes,
        format!("{sha256}  {archive_name}\n"),
        Some("2030-01-01T10:00:00Z"),
    )?;

    let page2_url = format!(
        "{}/repos/{RELEASE_REPOSITORY}/releases?per_page=100&page=2",
        fake.url()
    );
    // Page 1 carries only an incompatible/other-platform release plus Link rel="next" and an ETag.
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/releases"),
        CannedResponse {
            status: 200,
            headers: vec![
                ("ETag".into(), "\"page1-only-etag\"".into()),
                ("Link".into(), format!("<{page2_url}>; rel=\"next\"")),
            ],
            body: serde_json::json!([{
                "tag_name": "v99.0.0",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {
                        "name": "SHA256SUMS",
                        "state": "uploaded",
                        "browser_download_url": format!("{}/repos/{RELEASE_REPOSITORY}/releases/assets/9001", fake.url()),
                        "url": format!("{}/repos/{RELEASE_REPOSITORY}/releases/assets/9001", fake.url())
                    },
                    {
                        "name": "instrukt-v99.0.0-other-target.tar.gz",
                        "state": "uploaded",
                        "browser_download_url": format!("{}/repos/{RELEASE_REPOSITORY}/releases/assets/9002", fake.url()),
                        "url": format!("{}/repos/{RELEASE_REPOSITORY}/releases/assets/9002", fake.url())
                    }
                ]
            }]),
        },
    )?;
    // Page 2 returns the compatible release for the host target backed by FakeGitHub's real download route.
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/releases"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!([{
                "tag_name": tag,
                "draft": false,
                "prerelease": false,
                "assets": [
                    {
                        "name": "SHA256SUMS",
                        "state": "uploaded",
                        "browser_download_url": format!("{}/downloads/{RELEASE_REPOSITORY}/{tag}/SHA256SUMS", fake.url()),
                    },
                    {
                        "name": archive_name,
                        "state": "uploaded",
                        "browser_download_url": format!("{}/downloads/{RELEASE_REPOSITORY}/{tag}/{archive_name}", fake.url()),
                    }
                ]
            }]),
        },
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(run_version(&target_bin)?, format!("instrukt {candidate}"));

    // Multi-page poll must NOT persist page-1's ETag (otherwise a later 304 on page 1 would hide page-2 updates).
    let state: SelfUpdateState = serde_json::from_slice(&std::fs::read(
        env.instrukt_home().join("state/self-update.json"),
    )?)?;
    assert_eq!(
        state.etag, None,
        "page-1 ETag must be withheld after multi-page stable poll"
    );
    Ok(())
}

#[test]
fn stable_self_update_stops_after_page1_when_host_target_present_and_keeps_etag() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;
    let call_log = env.path("install-calls.log");

    let candidate = next_patch_version()?;
    let tag = format!("v{candidate}");
    let (archive_name, archive_bytes, sha256) =
        build_release_archive(&candidate, &stub_binary(&candidate, &call_log))?;
    publish_release(
        &fake,
        &tag,
        archive_name.clone(),
        archive_bytes,
        format!("{sha256}  {archive_name}\n"),
        Some("2030-01-01T10:00:00Z"),
    )?;

    let page2_url = format!(
        "{}/repos/{RELEASE_REPOSITORY}/releases?per_page=100&page=2",
        fake.url()
    );
    // Page 1 carries a ready host-target release AND a Link rel="next" header
    // (simulating >100 historical releases). Polling must stop after page 1
    // and retain page-1's ETag so subsequent idle polls stay 304 Not Modified.
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/releases"),
        CannedResponse {
            status: 200,
            headers: vec![
                ("ETag".into(), "\"page1-complete-etag\"".into()),
                ("Link".into(), format!("<{page2_url}>; rel=\"next\"")),
            ],
            body: serde_json::json!([{
                "tag_name": tag,
                "draft": false,
                "prerelease": false,
                "assets": [
                    {
                        "name": "SHA256SUMS",
                        "state": "uploaded",
                        "browser_download_url": format!("{}/downloads/{RELEASE_REPOSITORY}/{tag}/SHA256SUMS", fake.url()),
                    },
                    {
                        "name": archive_name,
                        "state": "uploaded",
                        "browser_download_url": format!("{}/downloads/{RELEASE_REPOSITORY}/{tag}/{archive_name}", fake.url()),
                    }
                ]
            }]),
        },
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(run_version(&target_bin)?, format!("instrukt {candidate}"));

    let release_requests: Vec<_> = fake
        .requests()?
        .into_iter()
        .filter(|req| req.path.ends_with("/releases"))
        .collect();
    assert_eq!(
        release_requests.len(),
        1,
        "poller must stop after page 1 when page 1 already carries a host-target release: {release_requests:?}"
    );
    let state: SelfUpdateState = serde_json::from_slice(&std::fs::read(
        env.instrukt_home().join("state/self-update.json"),
    )?)?;
    assert_eq!(
        state.etag.as_deref(),
        Some("\"page1-complete-etag\""),
        "page-1 ETag must be preserved when polling stops at page 1"
    );
    Ok(())
}

#[test]
fn local_edge_build_floors_version_at_highest_reachable_stable_tag() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    let sha_a = fixture.author.head();
    // Publish a canonical stable release tag v0.2.0 directly on commit A while Cargo.toml stays at 0.1.0.
    fixture.author.git(["tag", "v0.2.0", &sha_a]);
    fixture
        .author
        .git(["push", "--quiet", "origin", "refs/tags/v0.2.0"]);

    install_edge_baseline(
        &env,
        &fake,
        &target_bin,
        &sha_a[..12],
        "baseline-tag-floor.log",
    )?;
    let sha_b = fixture.commit_package("0.1.0", "canonical", None, "advance main past v0.2.0")?;
    main_ci(&fake, &sha_b, "success")?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    assert_eq!(
        run_version(&target_bin)?,
        format!("instrukt 0.2.0+local.{sha_b}")
    );
    Ok(())
}
