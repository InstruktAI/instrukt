//! Maintenance worker lifetime, CLI re-entry isolation, `run` takeover
//! before swap, and Linux `systemd-run` transient submission integration checks
//! (`project/instrukt/spec/domain/runner`).

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use anyhow::{Context as _, Result};
use instrukt_core::config::ReleaseChannel;
use instrukt_core::fsx::LockGuard;
#[cfg(target_os = "linux")]
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage, UpdateStandingStatus};

use super::{
    checkout, configure_machine, publish_edge_release, run_version, status_json, stub_binary,
    wait_for_self_update_idle,
};
use crate::common::{self, TestEnv};

#[test]
fn self_update_maintenance_runs_without_acquiring_runner_lock() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let _target = configure_machine(&mut env, &fake, ReleaseChannel::Stable, None)?;

    // Hold `state/runner.lock` exclusively (as a live `tick` or `run` would):
    // a regular `tick` skips as busy, whereas `tick --self-update` must still
    // complete its self-update poll and record `last_checked_at`.
    let state_dir = env.instrukt_home().join("state");
    std::fs::create_dir_all(&state_dir)?;
    let _runner_lock = LockGuard::try_acquire(&state_dir.join("runner.lock"))?
        .context("acquire exclusive state/runner.lock")?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick", "--self-update"]).success();

    let st = status_json(&env)?;
    assert_eq!(st["self_update"]["last_checked_at"], "2030-01-01T12:00:00Z");
    Ok(())
}

#[test]
fn maintenance_worker_yields_when_live_run_takes_over_before_swap() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    let sha_a = fixture.author.head();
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
    let sha_b = fixture.commit_package(
        "0.1.0",
        "canonical",
        Some((&barrier_entered, &barrier_release)),
        "commit B for takeover check",
    )?;
    super::main_ci(&fake, &sha_b, "success")?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "maintenance worker reaches build barrier",
        Duration::from_secs(60),
        || barrier_entered.exists(),
    );

    // Start a real live `instrukt run` process holding `state/runner.lock` while
    // the maintenance worker is still running, then release the barrier.
    let live_run = crate::fixtures::conversing::Running::spawn(
        env.instrukt_process(env.home())
            .args(["run"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );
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
    drop(live_run);

    // The maintenance worker yielded before atomic swap: target bytes and version
    // remain completely untouched.
    assert_eq!(
        std::fs::read(&target_bin)?,
        original_bytes,
        "maintenance worker must yield to live `instrukt run` before binary swap"
    );
    insta::assert_snapshot!(
        run_version(&target_bin)?.replace(sha_a12, "<sha_a12>"),
        @"instrukt 0.1.0+edge.<sha_a12>"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn install_refusing_systemd_run(env: &mut TestEnv) -> Result<()> {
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
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn linux_systemd_refusal_falls_back_to_published_edge_release() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;
    let sha_a = fixture.author.head();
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

    install_refusing_systemd_run(&mut env)?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");

    env.run(env.home(), ["tick"]).success();
    insta::assert_snapshot!(
        run_version(&target_bin)?.replace(sha_b12, "<sha_b12>"),
        @"instrukt 0.1.0+edge.<sha_b12>"
    );
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Ok.as_str()
    );
    assert_eq!(
        st["self_update"]["assessment"],
        UpdateAssessment::Healthy.as_str()
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn linux_systemd_refusal_with_no_published_change_records_install_failure() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;
    let sha_a = fixture.author.head();
    let sha_a12 = &sha_a[..12];
    let baseline_stub = stub_binary(&format!("0.1.0+edge.{sha_a12}"), &env.path("base.log"));
    std::fs::write(&target_bin, &baseline_stub)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_a12,
        &baseline_stub,
        "2030-01-01T11:00:00Z",
    )?;

    install_refusing_systemd_run(&mut env)?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");

    env.run(env.home(), ["tick"]).success();
    let st = status_json(&env)?;
    assert_eq!(
        st["self_update"]["standing"],
        UpdateStandingStatus::Failed.as_str()
    );
    assert_eq!(
        st["self_update"]["failure_stage"],
        UpdateFailureStage::Install.as_str()
    );
    Ok(())
}
