//! `project/instrukt/spec/feature/runner/thread-retention`: the runner
//! considers capture-verified purge of registered projects and keeps
//! pinned, standing and open-work threads.
#![allow(clippy::unwrap_used, reason = "isolated CLI setup")]

use crate::common::redis::RedisServer;
use crate::common::t3_readiness;
use crate::fixtures::documented;
use crate::fixtures::t3::FakeT3;
use crate::fixtures::workflow::Crew;
use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
use instrukt_runner::transport::EVENT_STREAM;

/// When the runner next runs its maintenance.
const NOW: &str = "2026-12-01T00:00:00Z";
/// Longer ago than the window, as of [`NOW`].
const LONG_AGO: &str = "2026-05-01T00:00:00Z";
/// Within the window, as of [`NOW`].
const RECENTLY: &str = "2026-11-28T00:00:00Z";

/// The crew's project with event responses on and a published procedure
/// that a fact starts a standing responsibility for, on a computer with a
/// retention window set; and the event transport it uses.
fn retaining() -> (Crew, RedisServer) {
    let crew = Crew::new();
    let redis = RedisServer::new(&crew.project.env);
    std::fs::write(
        crew.project.env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\ngithub:\n  api_url: {}\nrunner: {{runtime: t3, notify: 'off', archive_finished_after: 90d}}\nmodules: {{events: true}}\nredis:\n  cluster:\n    url: '{}'\n",
            crew.project.github.url(),
            redis.url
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
    (crew, redis)
}

/// A fact about the project, which starts its standing responsibility.
fn fact(crew: &Crew, redis: &RedisServer) {
    let computer =
        std::fs::read_to_string(crew.project.env.instrukt_home().join("state/machine-id")).unwrap();
    let event = serde_json::json!({"id":"changed","type":"example.changed","source":computer.trim(),"subject":"todo:demo","home":"project:demo","home_owner":"unresolved","time":"2026-11-05T00:00:00Z","data":{}});
    redis::cmd("XADD")
        .arg(EVENT_STREAM)
        .arg("*")
        .arg("event")
        .arg(event.to_string())
        .query::<String>(&mut redis.connection())
        .unwrap();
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
    let (mut crew, redis) = retaining();
    let t3 = FakeT3::create(&crew.project.env);
    t3.migrate_projection();
    let root = crew.root().to_path_buf();
    crew.project.env.run(&root, ["tick"]).success();
    fact(&crew, &redis);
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
    for thread in [&standing, &open, &creator, &plain, &pinned, &recent] {
        t3.settle_at(thread, LONG_AGO);
    }
    t3.pin_at(&pinned, LONG_AGO);
    t3.opened_at(&recent, RECENTLY);

    t3.human_dialogue_at(
        &plain,
        "Retentiongoldtoken human request.",
        "Retentiongoldtoken agent reply.",
        LONG_AGO,
    );
    crew.project.env.set_env("INSTRUKT_NOW", NOW);
    crew.project.env.run(&root, ["tick"]).success();
    let mut deferred = None;
    crate::common::wait_until(
        "retention's honest unavailable extraction outcome",
        std::time::Duration::from_secs(20),
        || {
            let result = crew
                .project
                .env
                .run(&root, ["events", "status", "--json"])
                .success();
            let status: serde_json::Value =
                serde_json::from_slice(&result.get_output().stdout).unwrap();
            let retention = &status["thread_retention"];
            if retention["last_pass"]["at"] != NOW {
                return false;
            }
            deferred = Some(retention.clone());
            true
        },
    );
    let status = deferred.unwrap();
    assert_eq!(
        status["last_pass"]["outcomes"],
        serde_json::json!([{"outcome":{"state":"deferred","cause":"extraction_unavailable"}}])
    );
    assert_eq!(status["outstanding"], serde_json::json!([]));
    // This composition has no extraction owner. Capture, work and standing
    // records are real, but no test hook can turn them into extraction proof.
    let result = crew
        .project
        .env
        .run(&root, ["history", "extract", "--json"])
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
                .run(&root, ["history", "extraction", &id, "--json"])
                .success();
            receipt = serde_json::from_slice(&result.get_output().stdout).unwrap();
            receipt["state"] == "completed"
        },
    );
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
    // A changed dialogue and post-finish activity cannot be lost either.
    t3.human_dialogue_at(
        &plain,
        "Renewedgoldtoken human request.",
        "Renewedgoldtoken reply.",
        RECENTLY,
    );
    crew.project.env.run(&root, ["tick"]).success();
    assert!(t3_readiness::archived(&crew.project.env).is_empty());
    let mut listed = t3.listed(&root);
    listed.sort();
    let mut kept = vec![standing, open, creator, plain, pinned, recent];
    kept.sort();
    assert_eq!(listed, kept);
}
