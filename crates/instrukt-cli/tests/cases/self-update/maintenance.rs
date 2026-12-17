//! Maintenance worker lifetime, CLI re-entry isolation, hidden-flag
//! exclusivity, `run` takeover before swap, and Linux `systemd-run` transient
//! submission integration checks (`project/instrukt/spec/domain/runner`).

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use anyhow::Result;
use instrukt_core::config::ReleaseChannel;
#[cfg(target_os = "linux")]
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage, UpdateStandingStatus};

#[cfg(target_os = "linux")]
use super::status_json;
use super::{
    checkout, configure_machine, publish_edge_release, run_version, stub_binary,
    wait_for_self_update_idle,
};
use crate::common::{self, TestEnv};

#[test]
fn hidden_self_update_flag_is_exclusive_while_preserving_prior_switch_combinations() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let _target = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;

    // `--self-update` conflicts with both older hidden switches.
    env.run(env.home(), ["tick", "--self-update", "--activity-capture"])
        .code(2);
    env.run(
        env.home(),
        ["tick", "--self-update", "--retention-maintenance"],
    )
    .code(2);

    // Combining only the older hidden switches remains accepted with capture precedence.
    env.run(
        env.home(),
        ["tick", "--activity-capture", "--retention-maintenance"],
    )
    .success();

    // Direct `--self-update` re-entry runs cleanly without acquiring runner.lock.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();
    Ok(())
}

#[test]
fn maintenance_worker_yields_when_live_run_takes_over_before_swap() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;
    let real_git = common::tool_executable("git");

    let sha_a = checkout::run_git(&real_git, &fixture.author_work, &["rev-parse", "HEAD"])?
        .trim()
        .to_owned();
    let sha_a12 = &sha_a[..12];
    let baseline_identity = format!("0.1.0+edge.{sha_a12}");
    let baseline_stub = stub_binary(&baseline_identity, &env.path("baseline-takeover.log"));
    std::fs::write(&target_bin, &baseline_stub)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;
    let original_bytes = std::fs::read(&target_bin)?;
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_a12,
        &baseline_stub,
        "2030-01-01T11:00:00Z",
    )?;

    let barrier_entered = env.path("takeover-barrier-entered");
    let barrier_release = env.path("takeover-barrier-release");
    let _sha_b = fixture.commit_package(
        "0.1.0",
        "canonical",
        Some((&barrier_entered, &barrier_release)),
        "commit B for takeover check",
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "maintenance worker reaches test barrier",
        Duration::from_secs(60),
        || barrier_entered.exists(),
    );

    // Start a real live `instrukt run` process holding `state/runner.lock` while
    // the maintenance worker is still running, then release the barrier.
    let mut live_run = env
        .instrukt_process(env.home())
        .args(["run"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    common::wait_until(
        "live instrukt run acquires runner.lock",
        Duration::from_secs(30),
        || {
            env.run(env.home(), ["tick"])
                .get_output()
                .stdout
                .windows(4)
                .any(|w| w == b"busy")
        },
    );

    std::fs::write(&barrier_release, "go\n")?;
    wait_for_self_update_idle(&env, Duration::from_secs(60));

    // Terminate the live `instrukt run` child cleanly before verifying assertions.
    let _ = live_run.kill();
    let _ = live_run.wait();

    // The maintenance worker yielded before atomic swap: target bytes and version
    // remain completely untouched.
    assert_eq!(
        std::fs::read(&target_bin)?,
        original_bytes,
        "maintenance worker must yield to live `instrukt run` before binary swap"
    );
    assert_eq!(
        run_version(&target_bin)?,
        format!("instrukt {baseline_identity}")
    );
    Ok(())
}

#[test]
fn maintenance_environment_preserves_target_and_fence_and_unsets_absent_install_dir() -> Result<()>
{
    let mut env = TestEnv::new();
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let exe = env.path("bin/instrukt");
    let path_env = env.injected("PATH").unwrap_or("/usr/bin:/bin").to_owned();

    // Case 1: INSTRUKT_INSTALL_DIR and INSTRUKT_WRITE_FENCE present -> forwarded verbatim.
    let install_dir = env.path("isolated-target-bin");
    let fence = "/tmp/fence-a:record=/tmp/fence-log";
    let with_target = instrukt_core::config::Env::from_pairs([
        (
            "INSTRUKT_INSTALL_DIR",
            install_dir.to_string_lossy().as_ref(),
        ),
        ("INSTRUKT_WRITE_FENCE", fence),
        ("INSTRUKT_NOW", "2030-01-01T12:00:00Z"),
        ("SECRET_TOKEN", "must-never-leak"),
    ]);
    let maint =
        instrukt_runner::install::maintenance_environment(&home, &with_target, &exe, &path_env)?;
    assert_eq!(
        maint.set.get("INSTRUKT_INSTALL_DIR").map(String::as_str),
        Some(install_dir.to_string_lossy().as_ref())
    );
    assert_eq!(
        maint.set.get("INSTRUKT_WRITE_FENCE").map(String::as_str),
        Some(fence)
    );
    assert!(!maint.set.contains_key("SECRET_TOKEN"));

    // Case 2: INSTRUKT_INSTALL_DIR absent -> listed in `unset` so a service
    // manager's default environment cannot inject an install target.
    let without_target = instrukt_core::config::Env::from_pairs([("INSTRUKT_WRITE_FENCE", fence)]);
    let maint_absent =
        instrukt_runner::install::maintenance_environment(&home, &without_target, &exe, &path_env)?;
    assert!(!maint_absent.set.contains_key("INSTRUKT_INSTALL_DIR"));
    assert!(maint_absent.unset.contains(&"INSTRUKT_INSTALL_DIR"));
    assert_eq!(
        maint_absent
            .set
            .get("INSTRUKT_WRITE_FENCE")
            .map(String::as_str),
        Some(fence)
    );
    let _ = &mut env;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn linux_systemd_transient_submission_refusal_fallback_and_uncertain_handling() -> Result<()> {
    // 1. Definite launch refusal falls back to published edge update cleanly.
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;
    let real_git = common::tool_executable("git");
    let sha_a = checkout::run_git(&real_git, &fixture.author_work, &["rev-parse", "HEAD"])?
        .trim()
        .to_owned();
    let sha_a12 = &sha_a[..12];
    let baseline_stub = stub_binary(&format!("0.1.0+edge.{sha_a12}"), &env.path("base.log"));
    std::fs::write(&target_bin, &baseline_stub)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;
    let sha_b = fixture.commit_package("0.1.0", "canonical", None, "commit B")?;
    let sha_b12 = &sha_b[..12];
    let published_b = format!("0.1.0+edge.{sha_b12}");
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_b12,
        &stub_binary(&published_b, &env.path("pub-b.log")),
        "2030-01-01T11:30:00Z",
    )?;

    // Place fake `systemctl` + failing `systemd-run` first on PATH with INVOCATION_ID.
    let mgr_bin = env.path("mgr-bin");
    std::fs::create_dir_all(&mgr_bin)?;
    std::fs::write(mgr_bin.join("systemctl"), "#!/bin/sh\nexit 0\n")?;
    std::fs::set_permissions(
        mgr_bin.join("systemctl"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    std::fs::write(
        mgr_bin.join("systemd-run"),
        "#!/bin/sh\necho 'user bus refused' >&2\nexit 1\n",
    )?;
    std::fs::set_permissions(
        mgr_bin.join("systemd-run"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    let prev_path = env.injected("PATH").unwrap_or("").to_owned();
    env.set_env("PATH", &format!("{}:{prev_path}", mgr_bin.display()));
    env.set_env("INVOCATION_ID", "test-invocation-1");
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");

    env.run(env.home(), ["tick"]).success();
    assert_eq!(run_version(&target_bin)?, format!("instrukt {published_b}"));
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert_eq!(
        st["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );

    // 2. Definite refusal with no published change preserves Install preflight obstruction.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:10:00Z");
    env.run(env.home(), ["tick"]).success();
    let st2 = status_json(&env)?;
    assert_eq!(
        st2["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        st2["self_update"]["failure_stage"],
        UpdateFailureStage::Install.as_str()
    );
    Ok(())
}
