//! `project/instrukt/spec/feature/runner/self-update`: channel-gated automatic
//! binary self-update, idempotency, failure preservation, and breaking-release
//! hold with local platform-event handoff.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result};
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, ReleaseChannel};
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage, UpdateStandingStatus};
use instrukt_runner::events::ReleaseHeld;
use instrukt_runner::self_update::{RELEASE_REPOSITORY, host_target_triple};
use sha2::{Digest as _, Sha256};

use crate::common::TestEnv;
use crate::common::github::{FakeGitHub, ReleaseAssetSeed, ReleaseSeed};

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

fn stub_binary(reported_version: &str, log_path: &Path) -> String {
    format!(
        "#!/bin/sh\n\
         set -eu\n\
         log=\"{log}\"\n\
         if [ \"${{1:-}}\" = \"--version\" ]; then\n\
           printf 'instrukt {ver}\\n'\n\
           exit 0\n\
         fi\n\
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
        log = log_path.display(),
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
) {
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
    );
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
        "  todos: true".to_owned(),
        "  history: false".to_owned(),
        "  events: false".to_owned(),
        "github:".to_owned(),
        format!("  api_url: {}", fake.url()),
    ];
    if let Some(script) = notify_script {
        lines.push("runner:".to_owned());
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

fn run_version(binary: &Path) -> Result<String> {
    let out = Command::new(binary).arg("--version").output()?;
    assert!(out.status.success(), "installed binary --version failed");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU1
#[test]
fn compatible_update_applies_converges_and_assesses_automatically() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = FakeGitHub::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;
    let call_log = env.path("install-calls.log");

    let candidate = "0.1.1";
    let (archive_name, archive_bytes, sha256) =
        build_release_archive(candidate, &stub_binary(candidate, &call_log))?;
    publish_release(
        &fake,
        "v0.1.1",
        archive_name.clone(),
        archive_bytes,
        format!("{sha256}  {archive_name}\n"),
        Some("2030-01-01T11:00:00Z"),
    );

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    insta::assert_snapshot!(run_version(&target_bin)?, @"instrukt 0.1.1");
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
    let fake = FakeGitHub::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;
    let sentinel = b"#!/bin/sh\necho sentinel-initial\n";
    std::fs::write(&target_bin, sentinel)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;

    let dummy_log = env.path("unused.log");
    let (name_same, bytes_same, sha_same) =
        build_release_archive("0.1.0", &stub_binary("0.1.0", &dummy_log))?;
    publish_release(
        &fake,
        "v0.1.0",
        name_same.clone(),
        bytes_same,
        format!("{sha_same}  {name_same}\n"),
        Some("2030-01-01T10:00:00Z"),
    );
    let (name_old, bytes_old, sha_old) =
        build_release_archive("0.0.9", &stub_binary("0.0.9", &dummy_log))?;
    publish_release(
        &fake,
        "v0.0.9",
        name_old.clone(),
        bytes_old,
        format!("{sha_old}  {name_old}\n"),
        Some("2029-12-01T10:00:00Z"),
    );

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
        fake.requests().iter().any(|req| {
            req.path.ends_with("/releases")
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
    let fake = FakeGitHub::start();
    let notify_log = env.path("notify.log");
    let notify_script = env.path("notify.sh");
    std::fs::write(
        &notify_script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"{}\"\n",
            notify_log.display()
        ),
    )?;
    std::fs::set_permissions(&notify_script, std::fs::Permissions::from_mode(0o700))?;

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
    let (archive_name, archive_bytes, _sha256) =
        build_release_archive("0.1.1", &stub_binary("0.1.1", &call_log))?;
    let wrong_sha = "0".repeat(64);
    publish_release(
        &fake,
        "v0.1.1",
        archive_name.clone(),
        archive_bytes,
        format!("{wrong_sha}  {archive_name}\n"),
        Some("2030-01-01T11:00:00Z"),
    );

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
    insta::assert_snapshot!(
        std::fs::read_to_string(&notify_log)?.trim(),
        @"self-update:failed:install:0.1.1"
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/self-update UC-SU4
#[test]
fn breaking_stable_release_holds_emits_local_platform_event_and_notifies_when_unsubscribed()
-> Result<()> {
    let mut env = TestEnv::new();
    let fake = FakeGitHub::start();
    let notify_log = env.path("notify.log");
    let notify_script = env.path("notify.sh");
    std::fs::write(
        &notify_script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"{}\"\n",
            notify_log.display()
        ),
    )?;
    std::fs::set_permissions(&notify_script, std::fs::Permissions::from_mode(0o700))?;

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
    let (name_b, bytes_b, sha_b) =
        build_release_archive("0.2.0", &stub_binary("0.2.0", &unused_log))?;
    publish_release(
        &fake,
        "v0.2.0",
        name_b.clone(),
        bytes_b,
        format!("{sha_b}  {name_b}\n"),
        Some("2030-01-01T11:00:00Z"),
    );

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    // Active binary is untouched and 0.2.0 is recorded as held.
    assert_eq!(std::fs::read(&target_bin)?, original);
    assert!(!unused_log.exists());
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Held.as_str()
    );
    assert_eq!(st["self_update"]["held_release"]["version"], "0.2.0");
    assert_eq!(st["self_update"]["held_release"]["tag"], "v0.2.0");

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
    assert_eq!(payload_json["held_release"], "0.2.0");
    assert_eq!(payload_json["held_tag"], "v0.2.0");
    assert_eq!(payload_json["active_release"], instrukt_core::BUILD_VERSION);

    // Unattended anomaly notification fires once when no platform subscriber is active.
    let first_notify = std::fs::read_to_string(&notify_log)?.trim().to_owned();
    insta::assert_snapshot!(
        first_notify,
        @"self-update:held:v0.2.0:inspect-with-instrukt-status-and-upgrade-manually"
    );

    // Subsequent poll deduplicates both the platform event and the notification.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:06:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(count_held()?, 1);
    assert_eq!(std::fs::read_to_string(&notify_log)?.trim(), first_notify);
    Ok(())
}
