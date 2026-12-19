//! Outside-call cost accounting checks comparing operator-visible
//! `instrukt status --json` per-caller `outside_calls` deltas against
//! independent loopback HTTP and fixture Git request ledgers
//! (`project/instrukt/spec/domain/runner`, Edge update call costs).

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use anyhow::{Context, Result};
use instrukt_core::config::{PROJECT_SCHEMA_VERSION, ReleaseChannel};
use instrukt_core::fsx::LockGuard;
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage, UpdateStandingStatus};
use instrukt_runner::self_update::RELEASE_REPOSITORY;
use jiff::{SignedDuration, Timestamp};

use super::{
    checkout, configure_machine, publish_edge_release, status_json, stub_binary,
    wait_for_self_update_idle,
};
use crate::common::github::CannedResponse;
use crate::common::{self, TestEnv};

/// Extracts total `(charged, uncharged)` counts for `caller` across all
/// services reported in `instrukt status --json` (`outside_calls.services`).
fn caller_totals(status: &serde_json::Value, caller: &str) -> (u64, u64) {
    let mut charged = 0u64;
    let mut uncharged = 0u64;
    if let Some(services) = status["outside_calls"]["services"].as_array() {
        for svc in services {
            if let Some(callers) = svc["top_callers"].as_array() {
                for entry in callers {
                    if entry["caller"].as_str() == Some(caller) {
                        charged += entry["charged"].as_u64().unwrap_or(0);
                        uncharged += entry["uncharged"].as_u64().unwrap_or(0);
                    }
                }
            }
        }
    }
    (charged, uncharged)
}

/// The maintenance worker releases the update lock before the CLI commits
/// its call counts. Use the independent Git log to identify that handover.
fn metered_status(
    env: &TestEnv,
    fixture: &checkout::CheckoutFixture,
) -> Result<(u64, serde_json::Value)> {
    wait_for_self_update_idle(env, Duration::from_secs(15));
    let git_calls = fixture.remote_git_calls()?.len() as u64;
    let mut status = None;
    common::wait_until(
        &format!("self-update meter to record {git_calls} Git calls"),
        Duration::from_secs(15),
        || {
            status = status_json(env).ok();
            status.as_ref().is_some_and(|st| {
                let (charged, uncharged) = caller_totals(st, "runner.self_update.git");
                charged + uncharged >= git_calls
            })
        },
    );
    Ok((
        git_calls,
        status.context("missing self-update meter status")?,
    ))
}

#[test]
fn hourly_idle_busy_and_not_due_polls_match_independent_release_ledger() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;

    let sha_a = "1".repeat(40);
    let sha_a12 = &sha_a[..12];
    let baseline = format!("0.1.0+edge.{sha_a12}");
    let stub = stub_binary(&baseline, &env.path("idle-cost.log"));
    std::fs::write(&target_bin, &stub)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;
    publish_edge_release(&fake, "0.1.0", sha_a12, &stub, "2030-01-01T11:00:00Z")?;

    // Drive one full UTC hour (12 due polls at 5-minute cadence = ceil(3600 / 300)).
    let start: Timestamp = "2030-01-01T12:00:00Z".parse()?;
    for step in 0..12i64 {
        let at = start + SignedDuration::from_secs(step * 300);
        env.set_env("INSTRUKT_NOW", &at.to_string());
        env.run(env.home(), ["tick"]).success();
    }

    let reqs_after_hour = fake.requests()?.len() as u64;
    // Pass 1: 1 metadata (200) + 1 SHA256SUMS = 2. Passes 2..=12: 11 conditional 304s = 11. Total = 13.
    assert_eq!(reqs_after_hour, 13);

    // A not-due tick 1 minute later spends zero requests.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:56:00Z");
    env.run(env.home(), ["tick"]).success();
    assert_eq!(fake.requests()?.len() as u64, reqs_after_hour);

    // A due tick while `state/self-update.lock` is busy spends zero requests.
    let lock = LockGuard::try_acquire(&env.instrukt_home().join("state/self-update.lock"))?
        .expect("acquire self-update.lock");
    env.set_env("INSTRUKT_NOW", "2030-01-01T13:05:00Z");
    env.run(env.home(), ["tick"]).success();
    drop(lock);
    assert_eq!(fake.requests()?.len() as u64, reqs_after_hour);

    // Operator-visible `outside_calls` totals match independent loopback counts.
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:59:00Z");
    let st = status_json(&env)?;
    let (rel_charged, rel_uncharged) = caller_totals(&st, "runner.self_update");
    assert_eq!(rel_charged + rel_uncharged, reqs_after_hour);
    assert_eq!(caller_totals(&st, "runner.self_update.ancestry"), (0, 0));
    assert_eq!(caller_totals(&st, "runner.self_update.git"), (0, 0));
    assert_eq!(caller_totals(&st, "runner.self_update.cargo"), (0, 0));
    Ok(())
}

#[test]
fn remote_ancestry_proof_elides_equality_compares_and_matches_ledger() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;

    let sha_b = "2".repeat(40);
    let sha_b12 = &sha_b[..12];
    let local_id = format!("0.1.0+local.{sha_b}");
    std::fs::write(&target_bin, stub_binary(&local_id, &env.path("local.log")))?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;

    // Publish equal-commit edge B with main == B: both compares are elided (only 2 ref reads!).
    let rejoin_id = format!("0.1.0+edge.{sha_b12}");
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_b12,
        &stub_binary(&rejoin_id, &env.path("rejoin.log")),
        "2030-01-01T11:30:00Z",
    )?;
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/git/ref/tags/edge"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({ "object": { "sha": sha_b, "type": "commit" } }),
        },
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

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();

    let reqs = fake.requests()?;
    let ancestry_reqs = reqs
        .iter()
        .filter(|r| r.path.contains("/git/ref/") || r.path.contains("/compare/"))
        .count() as u64;
    let release_reqs = reqs.len() as u64 - ancestry_reqs;
    assert_eq!(
        ancestry_reqs, 2,
        "equality must elide both compare requests"
    );
    assert_eq!(
        release_reqs, 3,
        "release metadata + SHA256SUMS + selected archive"
    );

    let st = status_json(&env)?;
    assert_eq!(
        caller_totals(&st, "runner.self_update.ancestry"),
        (ancestry_reqs, 0)
    );
    let (rel_charged, rel_uncharged) = caller_totals(&st, "runner.self_update");
    assert_eq!(rel_charged + rel_uncharged, release_reqs);
    Ok(())
}

#[test]
fn local_build_failed_tip_and_multiple_projects_match_independent_ledgers() -> Result<()> {
    let mut env = TestEnv::new();
    let fake = crate::common::github::start();
    let target_bin = configure_machine(&mut env, &fake, ReleaseChannel::Edge, None)?;
    let fixture = checkout::CheckoutFixture::setup(&mut env, true)?;

    let sha_a = fixture.author.head();
    let sha_a12 = &sha_a[..12];
    let baseline = format!("0.1.0+edge.{sha_a12}");
    let baseline_stub = stub_binary(&baseline, &env.path("cost-base.log"));
    std::fs::write(&target_bin, &baseline_stub)?;
    std::fs::set_permissions(&target_bin, std::fs::Permissions::from_mode(0o755))?;
    publish_edge_release(
        &fake,
        "0.1.0",
        sha_a12,
        &baseline_stub,
        "2030-01-01T11:00:00Z",
    )?;

    // 1. Cold local build on commit B: 3 git ops (ls-remote + fetch + recheck ls-remote),
    //    1 opaque cargo fetch (0 offline metadata/build calls), 2 release reads and 1 CI read.
    let sha_b = fixture.commit_package("0.1.0", "canonical", None, "cost commit B")?;
    super::main_ci(&fake, &sha_b, "success")?;
    let expected_b = format!("0.1.0+local.{sha_b}");
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:00:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "local build B completes and hands over meter",
        Duration::from_secs(120),
        || {
            status_json(&env).ok().is_some_and(|st| {
                st["self_update"]["standing"] == UpdateStandingStatus::Ok.as_str()
                    && st["self_update"]["assessment"] == UpdateAssessment::Healthy.as_str()
                    && st["self_update"]["assessed_release"] == expected_b
            })
        },
    );
    let (git_after_b, st_b) = metered_status(&env, &fixture)?;
    let rel_after_b = fake.requests()?.len() as u64;
    assert_eq!(git_after_b, 3);
    assert_eq!(
        caller_totals(&st_b, "runner.self_update.git"),
        (git_after_b, 0)
    );
    assert_eq!(caller_totals(&st_b, "runner.self_update.cargo"), (1, 0));
    let (rc_b, ru_b) = caller_totals(&st_b, "runner.self_update");
    assert_eq!(caller_totals(&st_b, "runner.self_update.ci"), (1, 0));
    assert_eq!(rc_b + ru_b + 1, rel_after_b);

    // 2. Register a second unrelated project and run an idle wake at 12:06:00Z.
    //    Project count must NOT multiply git tip queries or trigger fetches/cargo.
    let extra_repo = env.git_repo("extra-project");
    std::fs::write(
        extra_repo.path().join("instrukt.yaml"),
        [
            format!("schema_version: {PROJECT_SCHEMA_VERSION}"),
            "project: other-project".to_owned(),
            "modules:".to_owned(),
            "  todos: false".to_owned(),
            "github:".to_owned(),
            "  repository: OtherOrg/other-project".to_owned(),
            String::new(),
        ]
        .join("\n"),
    )?;
    extra_repo.commit("seed other");
    env.run(extra_repo.path(), ["init"]).success();
    env.run(extra_repo.path(), ["sync"]).success();

    // Provide remote ancestry proof for the post-local-swap unconditional release poll
    // (local.B vs older edge.A -> settles ETag on A with no downgrade).
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/git/ref/tags/edge"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({ "object": { "sha": sha_a, "type": "commit" } }),
        },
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
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/compare/{sha_a}...{sha_b}"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({ "status": "ahead" }),
        },
    )?;
    fake.respond_once(
        "GET",
        &format!("/repos/{RELEASE_REPOSITORY}/compare/{sha_b}...{sha_a}"),
        CannedResponse {
            status: 200,
            headers: vec![],
            body: serde_json::json!({ "status": "behind" }),
        },
    )?;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:06:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "idle wake settles at 12:06",
        Duration::from_secs(30),
        || {
            status_json(&env)
                .ok()
                .is_some_and(|st| st["self_update"]["last_checked_at"] == "2030-01-01T12:06:00Z")
        },
    );
    let (git_after_idle, st_idle) = metered_status(&env, &fixture)?;
    assert_eq!(
        git_after_idle - git_after_b,
        1,
        "idle wake with 2 registered projects must run at most 1 tip query"
    );
    assert_eq!(
        caller_totals(&st_idle, "runner.self_update.git"),
        (git_after_idle, 0)
    );
    assert_eq!(caller_totals(&st_idle, "runner.self_update.cargo"), (1, 0));

    // 3. Advance to failing commit X -> builds/fails once, then unchanged failed-tip wake
    //    spends 1 charged 304 + 1 git tip query and ZERO ancestry, fetch, or cargo calls.
    let sha_x = fixture.commit_package("0.1.0", "broken", None, "cost failing X")?;
    super::main_ci(&fake, &sha_x, "success")?;
    env.set_env("INSTRUKT_NOW", "2030-01-01T12:12:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until("failing commit X settles", Duration::from_secs(120), || {
        status_json(&env).ok().is_some_and(|st| {
            st["self_update"]["standing"] == UpdateStandingStatus::Failed.as_str()
                && st["self_update"]["failure_stage"] == UpdateFailureStage::Install.as_str()
        })
    });
    let (git_before_repeat, st_fail) = metered_status(&env, &fixture)?;
    assert_eq!(
        caller_totals(&st_fail, "runner.self_update.git"),
        (git_before_repeat, 0)
    );
    let (cargo_before_repeat, _) = caller_totals(&st_fail, "runner.self_update.cargo");
    let (anc_before_repeat, _) = caller_totals(&st_fail, "runner.self_update.ancestry");
    let rel_reqs_before_repeat = fake.requests()?.len() as u64;

    env.set_env("INSTRUKT_NOW", "2030-01-01T12:18:00Z");
    env.run(env.home(), ["tick"]).success();
    common::wait_until(
        "unchanged failed wake settles",
        Duration::from_secs(30),
        || {
            status_json(&env)
                .ok()
                .is_some_and(|st| st["self_update"]["last_checked_at"] == "2030-01-01T12:18:00Z")
        },
    );
    let (git_after_repeat, st_repeat) = metered_status(&env, &fixture)?;
    assert_eq!(git_after_repeat, git_before_repeat + 1);
    assert_eq!(
        caller_totals(&st_repeat, "runner.self_update.git"),
        (git_before_repeat + 1, 0),
        "unchanged failed tip spends only 1 tip query"
    );
    assert_eq!(
        caller_totals(&st_repeat, "runner.self_update.cargo"),
        (cargo_before_repeat, 0),
        "unchanged failed tip spends zero cargo calls"
    );
    assert_eq!(
        caller_totals(&st_repeat, "runner.self_update.ancestry"),
        (anc_before_repeat, 0),
        "unchanged failed tip spends zero ancestry calls"
    );
    // Settled 304 on unchanged edge A adds exactly 1 metadata request.
    assert_eq!(fake.requests()?.len() as u64 - rel_reqs_before_repeat, 1);
    Ok(())
}
