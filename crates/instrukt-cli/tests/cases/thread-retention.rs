//! `project/instrukt/spec/feature/runner/thread-retention`: the runner
//! considers capture-verified purge of registered projects and keeps
//! pinned, standing and open-work threads.
#![allow(clippy::unwrap_used, reason = "isolated CLI setup")]

use crate::common::nats::NatsServer;
use crate::common::t3_readiness;
use crate::fixtures::documented;
use crate::fixtures::t3::FakeT3;
use crate::fixtures::workflow::Crew;
use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
use instrukt_runner::{
    thread_retention::{Outcome, Report},
    transport::EventScope,
};
use instrukt_runtime::purge::Cleanup;
use std::collections::BTreeMap;

/// When the runner next runs its maintenance.
const NOW: &str = "2026-12-01T00:00:00Z";
/// Longer ago than the window, as of [`NOW`].
const LONG_AGO: &str = "2026-05-01T00:00:00Z";
/// Within the window, as of [`NOW`].
const RECENTLY: &str = "2026-11-28T00:00:00Z";
/// Longer ago than the window, as of when [`RECENTLY`]'s activity is quiet again.
const AGAIN: &str = "2027-03-01T00:00:00Z";

/// The crew's project with event responses on and a published procedure
/// that a fact starts a standing responsibility for, on a computer with a
/// retention window set; and the event transport it uses.
fn retaining() -> (Crew, NatsServer) {
    let crew = Crew::new();
    let nats = NatsServer::new();
    std::fs::write(
        crew.project.env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\ngithub:\n  api_url: {}\nrunner: {{runtime: t3, notify: 'off', purge_finished_after: 90d}}\nllm: {{screening: {{url: http://127.0.0.1:1/v1, model: test-screener}}}}\nmodules: {{events: true}}\n{}",
            crew.project.github.url(),
            nats.declaration(&crew.project.env, None)
        ),
    )
    .unwrap();
    crew.project.repo.write(
        "docs/domain/reactions/procedure/respond.md",
        &documented::snippet(
            "procedure",
            "Respond",
            "Handle external facts.",
            "role: responder\nsubscription_home: project\nsubscriptions: [example.changed]\n",
            &[],
            "Inspect current subject state and reconcile the event.\n",
        ),
    );
    crew.project.repo.commit("docs: publish a reaction");
    crew.project.repo.git(["push", "--quiet", "origin", "main"]);
    documented::sync(&crew.project.env, &crew.project.repo);
    (crew, nats)
}

/// A fact about the project, which starts its standing responsibility.
fn fact(crew: &Crew, nats: &NatsServer) {
    let computer =
        std::fs::read_to_string(crew.project.env.instrukt_home().join("state/machine-id")).unwrap();
    let event = serde_json::json!({"id":"changed","type":"example.changed","source":computer.trim(),"subject":"todo:demo","home":"project:demo","home_owner":"unresolved","time":"2026-11-05T00:00:00Z","data":{}});
    nats.publish(
        EventScope::Local.subject(),
        "changed",
        event.to_string().as_bytes(),
    );
}

/// A todo `slug` the session of thread `thread` claimed to work on.
fn claimed(crew: &mut Crew, slug: &str, thread: &str) {
    crew.project.env.set_env("T3CODE_THREAD_ID", thread);
    crew.project.create(slug, "change", "Keep list depth.");
    crew.write(slug, "implementation-plan", "Track depth.");
    crew.write(slug, "plan-review-findings", "No findings.");
    crew.stamp(slug, &["--verdict", "approve", "--phase", "plan_review"]);
    crew.next("work", slug);
}

// spec: project/instrukt/spec/feature/runner/thread-retention UC-TR1
#[test]
fn finished_dialogue_is_deleted_only_after_current_capture() {
    let (mut crew, nats) = retaining();
    let t3 = FakeT3::create(&crew.project.env);
    t3.migrate_projection();
    // The fake server advertises the evaluated release, as the real one does.
    t3_readiness::update(&crew.project.env, |snapshot| {
        snapshot["environment"] = serde_json::json!({
            "environmentId": "retention-fixture",
            "serverVersion": include_str!("../../../instrukt-runtime-t3/t3.version").trim(),
            "orchestrationProtocolVersion": 2,
            "platform": {"os": "darwin", "arch": "arm64"},
        });
    });
    let root = crew.root().to_path_buf();
    crew.project.env.run(&root, ["tick"]).success();
    fact(&crew, &nats);
    crew.project.env.run(&root, ["tick"]).success();
    let standing = t3.native_id("s1");

    t3.next_thread_id("lead-open");
    let open = t3.developer_starts_in(&root);
    claimed(&mut crew, "open", &open);
    t3.next_thread_id("lead-creator");
    let creator = t3.developer_starts_in(&root);
    crew.project.env.set_env("T3CODE_THREAD_ID", &creator);
    crew.project
        .create("creator-only", "change", "Preserve the recorded creator.");
    let plain = t3.developer_starts_in(&root);
    let pinned = t3.developer_starts_in(&root);
    let recent = t3.developer_starts_in(&root);
    // Every thread is finished human dialogue quiet beyond the window; only
    // protection, a pin or renewed activity tells them apart.
    for thread in [&standing, &open, &creator, &pinned, &recent] {
        t3.human_dialogue_at(thread, "Kept request.", "Kept reply.", LONG_AGO);
    }
    t3.human_dialogue_at(
        &plain,
        "Retentiongoldtoken human request.",
        "Retentiongoldtoken agent reply.",
        LONG_AGO,
    );
    t3.pin_at(&pinned, LONG_AGO);
    t3.opened_at(&recent, RECENTLY);
    let session = |thread: &str| format!("t3:{thread}");

    // Before history captured the dialogue, nothing is eligible, and each
    // thread is kept for its own reason.
    crew.project.env.set_env("INSTRUKT_NOW", NOW);
    let status = retain(&crew, &root);
    assert_eq!(
        causes(&status),
        BTreeMap::from([
            (session(&standing), "protected"),
            (session(&open), "protected"),
            (session(&creator), "protected"),
            (session(&pinned), "pinned"),
            (session(&plain), "capture_absent"),
        ])
    );

    // Captured, the unprotected thread waits only on the extraction owner
    // this composition does not have; no test hook stands in for it.
    extract(&crew, &root);
    let result = crew
        .project
        .env
        .run(&root, ["history", "search", "Retentiongoldtoken", "--json"])
        .success();
    let found: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(
        found["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value["conversation"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![plain.as_str()]
    );
    let status = retain(&crew, &root);
    assert_eq!(
        causes(&status)[session(&plain).as_str()],
        "extraction_unavailable"
    );

    // Renewed activity keeps it until the quiet window has elapsed again, and
    // then the changed dialogue needs its own capture.
    t3.human_dialogue_at(
        &plain,
        "Renewedgoldtoken human request.",
        "Renewedgoldtoken reply.",
        RECENTLY,
    );
    assert!(!causes(&retain(&crew, &root)).contains_key(session(&plain).as_str()));
    crew.project.env.set_env("INSTRUKT_NOW", AGAIN);
    assert_eq!(
        causes(&retain(&crew, &root))[session(&plain).as_str()],
        "capture_stale"
    );
    extract(&crew, &root);
    assert_eq!(
        causes(&retain(&crew, &root))[session(&plain).as_str()],
        "extraction_unavailable"
    );
    // Neither held nor failed cleanup at the same bound blocks selection.
    t3.retention_cleanup(64, Cleanup::Held);
    t3.retention_cleanup(64, Cleanup::Failed);
    let status = retain(&crew, &root);
    let report: Report = serde_json::from_value(status["last_pass"].clone()).unwrap();
    assert!(!report.outcomes.iter().any(|entry| matches!(
        entry.outcome,
        Outcome::Deferred {
            cause: instrukt_runner::thread_retention::Deferral::OutstandingLimit
        }
    )));
    assert!(report.outcomes.iter().any(|entry| matches!(
        entry.outcome,
        Outcome::Deleted {
            cleanup: Cleanup::Held
        }
    )));
    assert!(report.outcomes.iter().any(|entry| matches!(
        entry.outcome,
        Outcome::Deleted {
            cleanup: Cleanup::Failed
        }
    )));
    assert_eq!(report.cleanup.as_ref().unwrap().held.count, 64);
    assert_eq!(report.cleanup.as_ref().unwrap().failed.count, 64);
    assert_eq!(
        causes(&status)[session(&plain).as_str()],
        "extraction_unavailable"
    );
    t3.clear_retention_cleanup();
    // Native work at the bound blocks new commands before eligibility.
    t3.retention_cleanup(64, Cleanup::InProgress);
    let status = retain(&crew, &root);
    let report: Report = serde_json::from_value(status["last_pass"].clone()).unwrap();
    assert!(report.outcomes.iter().any(|entry| matches!(
        entry.outcome,
        Outcome::Deferred {
            cause: instrukt_runner::thread_retention::Deferral::OutstandingLimit
        }
    )));
    assert_eq!(report.cleanup.unwrap().in_progress.len(), 64);
    t3.clear_retention_cleanup();
    let mut listed = t3.listed(&root);
    listed.sort();
    let mut kept = vec![standing, open, creator, plain, pinned, recent];
    kept.sort();
    assert_eq!(listed, kept);
}

/// Runs the wake-up's retention pass and returns the retention status.
fn retain(crew: &Crew, root: &std::path::Path) -> serde_json::Value {
    crew.project
        .env
        .run(root, ["tick", "--retention-maintenance"])
        .success();
    let result = crew
        .project
        .env
        .run(root, ["events", "status", "--json"])
        .success();
    let status: serde_json::Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    status["thread_retention"].clone()
}

/// Each considered thread's public deferral cause in the last pass.
fn causes(status: &serde_json::Value) -> BTreeMap<String, &str> {
    status["last_pass"]["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["outcome"]["state"] == "deferred" && entry["session"].is_string())
        .map(|entry| {
            (
                entry["session"].as_str().unwrap().to_owned(),
                entry["outcome"]["cause"].as_str().unwrap(),
            )
        })
        .collect()
}

/// Requests extraction and waits for its completed outcome.
fn extract(crew: &Crew, root: &std::path::Path) {
    let result = crew
        .project
        .env
        .run(root, ["history", "extract", "--json"])
        .success();
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&result.get_output().stdout).unwrap();
    let id = receipt["receipt"].as_str().unwrap().to_owned();
    crate::common::wait_until(
        "the retained human dialogue",
        std::time::Duration::from_secs(20),
        || {
            if receipt["state"] == "completed" {
                return true;
            }
            assert_eq!(receipt["state"], "pending");
            let result = crew
                .project
                .env
                .run(root, ["history", "extraction", &id, "--json"])
                .success();
            receipt = serde_json::from_slice(&result.get_output().stdout).unwrap();
            receipt["state"] == "completed"
        },
    );
}
