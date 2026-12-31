//! Real-binary acceptance tests for maintenance attention
//! (`project/instrukt/spec/feature/runner/maintenance-attention`):
//! stuck mechanical upkeep reaches its standing owner once per distinct stuck
//! state, resolution and recurrence are each told once, and outside
//! unavailability wakes nobody.

use std::error::Error;
use std::net::TcpListener;
use std::process::Stdio;
use std::time::Duration;

use instrukt_core::state_db::rusqlite::Connection;
use instrukt_runner::events::EventEnvelope;
use instrukt_runner::maintenance::{
    CheckoutRefusal, CheckoutStalled, ProjectUpkeepRecovered, UpkeepArea,
};

use crate::common;
use crate::common::nats::NatsServer;
use crate::common::{Repo, TestEnv};
use crate::fixtures::conversing::Running;
use crate::fixtures::documented;
use crate::fixtures::t3::FakeT3;

struct MaintenanceHarness {
    env: TestEnv,
    repo: Repo,
    upstream: Repo,
    _nats: NatsServer,
    runtime: FakeT3,
}

impl MaintenanceHarness {
    fn new(subscriptions_yaml: &str) -> Result<Self, Box<dyn Error>> {
        let env = TestEnv::new();
        std::os::unix::fs::symlink(
            env!("CARGO_BIN_EXE_instrukt"),
            env.path("runtime-bin/instrukt"),
        )?;

        let repo = documented::project(
            &env,
            "demo",
            &[
                (
                    "instrukt.yaml",
                    format!(
                        "schema_version: {}\nproject: demo\nmodules:\n  todos: false\n",
                        instrukt_core::config::PROJECT_SCHEMA_VERSION
                    ),
                ),
                (
                    "docs/domain/maintenance/procedure/attend.md",
                    documented::snippet(
                        "procedure",
                        "Attend maintenance",
                        "Attend to maintenance obstructions on this computer.",
                        &format!(
                            "role: integrator\nsubscription_home: project\nsubscriptions: {subscriptions_yaml}\n"
                        ),
                        &[],
                        "Inspect current upkeep state before acting.\n",
                    ),
                ),
            ],
        );

        env.run(repo.path(), ["hooks", "install"]).success();
        documented::sync(&env, &repo);
        if !repo.git(["status", "--porcelain"]).is_empty() {
            repo.commit("fixture: include generated publication files");
            documented::sync(&env, &repo);
        }

        let origin = env.bare_remote("demo-origin");
        let origin_str = origin.to_str().ok_or("non-utf8 origin path")?;
        repo.git(["remote", "add", "origin", origin_str]);
        repo.git(["push", "--quiet", "-u", "origin", "main"]);
        let upstream = env.clone_repo(&origin, "upstream-work");

        let runtime = FakeT3::create(&env);
        let nats = NatsServer::new();
        let declaration = nats.declaration(&env, None);
        std::fs::write(
            env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3, disk_headroom_floor: 1}}\n{declaration}",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )?;

        let harness = Self {
            env,
            repo,
            upstream,
            _nats: nats,
            runtime,
        };
        // Initialize the NATS consumer group at stream tail on a healthy baseline.
        harness.tick();
        assert!(harness.upkeep_event_rows("instrukt.upkeep.%")?.is_empty());
        assert!(harness.runtime.threads().is_empty());
        Ok(harness)
    }

    fn tick(&self) {
        self.env.run(&self.env.path(""), ["tick"]).success();
    }

    fn push_upstream(&self, file: &str, body: &str, message: &str) -> String {
        self.upstream.write(file, body);
        let sha = self.upstream.commit(message);
        self.upstream.git(["push", "--quiet", "origin", "main"]);
        sha
    }

    fn upkeep_event_rows(
        &self,
        like_pattern: &str,
    ) -> Result<Vec<(String, String)>, Box<dyn Error>> {
        let db = Connection::open(self.env.instrukt_home().join("state/instrukt.db"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        let mut stmt =
            db.prepare("SELECT id, name FROM events WHERE name LIKE ?1 ORDER BY seq ASC")?;
        let rows = stmt
            .query_map([like_pattern], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn last_sweep_at(&self) -> Result<Option<String>, Box<dyn Error>> {
        let db = Connection::open(self.env.instrukt_home().join("state/instrukt.db"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        let mut stmt = db.prepare("SELECT last_sweep_at FROM wakeups LIMIT 1")?;
        Ok(stmt.query([])?.next()?.and_then(|row| row.get(0).ok()))
    }

    fn runner_admission(&self) -> Result<serde_json::Value, Box<dyn Error>> {
        let out = self
            .env
            .run(self.env.home(), ["events", "status", "--json"])
            .success();
        let status: serde_json::Value = serde_json::from_slice(&out.get_output().stdout)?;
        Ok(status["admission"]["runner"].clone())
    }
}

fn delivered_envelopes(message: &str) -> Vec<EventEnvelope> {
    message
        .lines()
        .filter_map(|line| serde_json::from_str::<EventEnvelope>(line).ok())
        .collect()
}

// spec: project/instrukt/spec/feature/runner/maintenance-attention UC-MA1
#[test]
fn a_developers_stuck_upkeep_reaches_its_standing_owner_once() -> Result<(), Box<dyn Error>> {
    let harness = MaintenanceHarness::new("['instrukt.upkeep.checkout.*']")?;
    let local_head = harness.repo.head();

    harness.push_upstream("upstream.txt", "v1\n", "feat: upstream v1");
    harness.repo.write("local-edit.txt", "uncommitted work\n");
    harness.repo.git(["add", "local-edit.txt"]);

    harness.tick();

    let rows = harness.upkeep_event_rows("instrukt.upkeep.checkout.%")?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, UpkeepArea::Checkout.stalled_type());
    assert_eq!(harness.runtime.threads().len(), 1);
    assert_eq!(harness.runtime.message_count("s1"), 1);

    let envelopes = delivered_envelopes(&harness.runtime.message("s1", 0));
    assert_eq!(envelopes.len(), 1);
    let envelope = &envelopes[0];
    assert_eq!(envelope.id, rows[0].0);
    assert_eq!(envelope.event_type, UpkeepArea::Checkout.stalled_type());
    assert_eq!(envelope.subject.to_string(), "project:demo");

    let stalled: CheckoutStalled =
        serde_json::from_value(serde_json::Value::Object(envelope.data.clone()))?;
    assert_eq!(stalled.project.as_str(), "demo");
    assert_eq!(stalled.refusal, CheckoutRefusal::LocalChanges);
    assert_eq!(stalled.local_head.as_deref(), Some(local_head.as_str()));
    assert_eq!(stalled.changed_paths, vec!["local-edit.txt".to_owned()]);
    assert_eq!(stalled.remote_holds_changes, Some(false));

    // Across a fresh runner process (restart) and an unrelated remote main
    // advance, the unchanged obstruction publishes and delivers nothing further.
    harness.runtime.set_status("s1", "idle");
    harness.tick();
    assert_eq!(
        harness
            .upkeep_event_rows("instrukt.upkeep.checkout.%")?
            .len(),
        1
    );
    assert_eq!(harness.runtime.message_count("s1"), 1);

    harness.push_upstream("unrelated.txt", "v2\n", "feat: unrelated upstream commit");
    harness.tick();
    assert_eq!(
        harness
            .upkeep_event_rows("instrukt.upkeep.checkout.%")?
            .len(),
        1
    );
    assert_eq!(harness.runtime.threads().len(), 1);
    assert_eq!(harness.runtime.message_count("s1"), 1);
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/maintenance-attention UC-MA2
#[test]
fn a_resolved_obstruction_is_told_and_its_return_is_told_again() -> Result<(), Box<dyn Error>> {
    let harness = MaintenanceHarness::new("['instrukt.upkeep.checkout.*']")?;

    let v1 = harness.push_upstream("upstream.txt", "v1\n", "feat: upstream v1");
    harness.repo.write("local-edit.txt", "uncommitted work\n");
    harness.repo.git(["add", "local-edit.txt"]);
    harness.tick();

    let rows = harness.upkeep_event_rows("instrukt.upkeep.checkout.%")?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, UpkeepArea::Checkout.stalled_type());
    let first_stalled_id = rows[0].0.clone();
    assert_eq!(harness.runtime.message_count("s1"), 1);
    harness.runtime.set_status("s1", "idle");

    // Clearing the obstruction lets mechanical fast-forward proceed and emits
    // one recovered event for the same project.
    harness.repo.git(["rm", "-f", "local-edit.txt"]);
    harness.tick();
    assert_eq!(harness.repo.head(), v1);

    let rows = harness.upkeep_event_rows("instrukt.upkeep.checkout.%")?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].1, UpkeepArea::Checkout.recovered_type());
    assert_eq!(harness.runtime.threads().len(), 1);
    assert_eq!(harness.runtime.message_count("s1"), 2);

    let recovered_envelopes = delivered_envelopes(&harness.runtime.message("s1", 1));
    assert_eq!(recovered_envelopes.len(), 1);
    assert_eq!(recovered_envelopes[0].id, rows[1].0);
    assert_eq!(
        recovered_envelopes[0].event_type,
        UpkeepArea::Checkout.recovered_type()
    );
    assert_eq!(recovered_envelopes[0].subject.to_string(), "project:demo");
    let recovered: ProjectUpkeepRecovered = serde_json::from_value(serde_json::Value::Object(
        recovered_envelopes[0].data.clone(),
    ))?;
    assert_eq!(recovered.project.as_str(), "demo");

    // A healthy follow-up tick emits nothing further.
    harness.runtime.set_status("s1", "idle");
    harness.tick();
    assert_eq!(
        harness
            .upkeep_event_rows("instrukt.upkeep.checkout.%")?
            .len(),
        2
    );
    assert_eq!(harness.runtime.message_count("s1"), 2);

    // A later recurrence reaches the standing agent as a new obstruction with a
    // distinct occurrence identity.
    harness.push_upstream("upstream-v2.txt", "v2\n", "feat: upstream v2");
    harness
        .repo
        .write("local-edit.txt", "uncommitted work returns\n");
    harness.repo.git(["add", "local-edit.txt"]);
    harness.tick();

    let rows = harness.upkeep_event_rows("instrukt.upkeep.checkout.%")?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].1, UpkeepArea::Checkout.stalled_type());
    assert_ne!(rows[2].0, first_stalled_id);
    assert_eq!(harness.runtime.threads().len(), 1);
    assert_eq!(harness.runtime.message_count("s1"), 3);

    let recurrence_envelopes = delivered_envelopes(&harness.runtime.message("s1", 2));
    assert_eq!(recurrence_envelopes.len(), 1);
    assert_eq!(recurrence_envelopes[0].id, rows[2].0);
    assert_ne!(recurrence_envelopes[0].id, first_stalled_id);
    assert_eq!(
        recurrence_envelopes[0].event_type,
        UpkeepArea::Checkout.stalled_type()
    );
    assert_eq!(recurrence_envelopes[0].subject.to_string(), "project:demo");
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/maintenance-attention UC-MA3
#[test]
fn an_outside_outage_wakes_nobody() -> Result<(), Box<dyn Error>> {
    let harness = MaintenanceHarness::new("['instrukt.upkeep.*']")?;

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let unreachable = format!("http://127.0.0.1:{port}/repo.git");
    harness
        .repo
        .git(["remote", "set-url", "origin", &unreachable]);

    for _ in 0..3 {
        harness.tick();
    }

    assert!(harness.upkeep_event_rows("instrukt.upkeep.%")?.is_empty());
    assert!(harness.runtime.threads().is_empty());
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/maintenance-attention UC-MA4
#[test]
fn unreadable_worktree_blocks_advance_and_reaches_owner_once() -> Result<(), Box<dyn Error>> {
    let mut harness = MaintenanceHarness::new("['instrukt.upkeep.checkout.*']")?;
    let local_head = harness.repo.head();
    let before_config = harness.repo.read("instrukt.yaml");
    let clock = harness.env.path("runner-clock");
    let set_clock = |at: &str| -> Result<(), Box<dyn Error>> {
        let next = clock.with_extension("next");
        std::fs::write(&next, at)?;
        std::fs::rename(&next, &clock)?;
        Ok(())
    };
    let startup = "2030-03-01T00:00:00Z";
    set_clock(startup)?;
    harness
        .env
        .set_env("INSTRUKT_NOW", &format!("@{}", clock.display()));

    let mut runner = Running::spawn(
        harness
            .env
            .instrukt_process(harness.env.home())
            .arg("run")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let wait_sweep = |expected: &str, label: &str| {
        common::wait_until(label, Duration::from_secs(20), || {
            harness.last_sweep_at().ok().flatten().as_deref() == Some(expected)
        });
    };
    wait_sweep(startup, "healthy startup sweep completes");
    assert!(harness.upkeep_event_rows("instrukt.upkeep.%")?.is_empty());

    // Flip only the isolated primary to bare and push a fast-forwardable upstream commit.
    harness.repo.git(["config", "core.bare", "true"]);
    let remote_head = harness.push_upstream("upstream.txt", "v1\n", "feat: upstream v1");
    let advance_kept_sweep = |at: &str, label: &str| -> Result<(), Box<dyn Error>> {
        set_clock(at)?;
        wait_sweep(at, label);
        let admission = harness.runner_admission()?;
        assert_eq!(admission["outcome"], "kept");
        assert_eq!(admission["at"], at);
        Ok(())
    };

    advance_kept_sweep("2030-03-01T00:35:00Z", "first refusal sweep completes")?;
    let rows = harness.upkeep_event_rows("instrukt.upkeep.checkout.%")?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, UpkeepArea::Checkout.stalled_type());

    common::wait_until(
        "checkout stall delivered to owner",
        Duration::from_secs(20),
        || {
            harness
                .runtime
                .threads()
                .first()
                .is_some_and(|id| harness.runtime.message_count(id) >= 1)
        },
    );
    assert_eq!(harness.runtime.threads().len(), 1);
    assert_eq!(harness.runtime.message_count("s1"), 1);

    let envelopes = delivered_envelopes(&harness.runtime.message("s1", 0));
    assert_eq!(envelopes.len(), 1);
    let envelope = &envelopes[0];
    assert_eq!(envelope.id, rows[0].0);
    assert_eq!(envelope.event_type, UpkeepArea::Checkout.stalled_type());
    assert_eq!(envelope.subject.to_string(), "project:demo");

    let stalled: CheckoutStalled =
        serde_json::from_value(serde_json::Value::Object(envelope.data.clone()))?;
    assert_eq!(stalled.project.as_str(), "demo");
    assert_eq!(stalled.refusal, CheckoutRefusal::FastForwardFailed);
    assert_eq!(stalled.local_head.as_deref(), Some(local_head.as_str()));
    assert_eq!(stalled.remote_main.as_deref(), Some(remote_head.as_str()));
    assert!(stalled.changed_paths.is_empty());
    assert_eq!(stalled.clean, None);
    let failure = stalled
        .failure
        .as_deref()
        .ok_or("missing checkout stall failure detail")?;
    insta::assert_snapshot!(
        failure,
        @"working-tree status check refused by git (exit status: 128)"
    );

    // A repeat sweep while the refusal persists leaves the checkout unchanged and sends no repeat.
    harness.runtime.set_status("s1", "idle");
    advance_kept_sweep("2030-03-01T01:10:00Z", "repeat refusal sweep completes")?;

    assert_eq!(
        harness
            .upkeep_event_rows("instrukt.upkeep.checkout.%")?
            .len(),
        1
    );
    assert_eq!(harness.runtime.threads().len(), 1);
    assert_eq!(harness.runtime.message_count("s1"), 1);
    assert_eq!(
        harness.repo.git(["rev-parse", "refs/heads/main"]),
        local_head
    );
    assert_eq!(harness.repo.git(["config", "--get", "core.bare"]), "true");
    assert!(!harness.repo.path().join("upstream.txt").exists());
    assert_eq!(harness.repo.read("instrukt.yaml"), before_config);

    runner.stop();
    Ok(())
}
