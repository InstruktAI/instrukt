//! Scoped source publication and recovery through instrukt tick and real
//! NATS servers.
#![allow(clippy::unwrap_used, reason = "test: failed steps fail the test")]

use crate::common;
use crate::fixtures::event_transport as transport_support;
use crate::fixtures::workflow;
use common::nats::NatsServer;
use common::nats_proxy::{NatsGate, Rule};
use instrukt_runner::transport::EventScope;
use transport_support::Computer;

fn envelope(computer: &Computer, id: &str, name: &str) -> String {
    serde_json::json!({"id":id, "type":name, "source":computer.computer(), "subject":"todo:sample", "time":"2026-11-05T00:00:00Z", "data":{}, "home":"project:fork", "home_owner":"unresolved"}).to_string()
}

fn pending_publication(computer: &Computer) -> bool {
    computer
        .db()
        .query_row(
            "SELECT publication_state = 'pending' FROM events",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET1
#[test]
fn a_local_runner_occurrence_is_published_only_to_the_local_endpoint() {
    let computer = Computer::new();
    let cluster = NatsServer::new();
    let local = NatsServer::new();
    computer.config(&cluster, Some(&local));
    computer.tick();
    computer.change();
    computer.tick();
    assert_eq!(
        (
            local.messages(EventScope::Local.stream()).len(),
            cluster.messages(EventScope::Local.stream()).len(),
            cluster.messages(EventScope::Cluster.stream()).len()
        ),
        (1, 0, 0)
    );
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET3
#[test]
fn an_absent_cluster_endpoint_reports_the_local_fallback() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.env.run(&computer.env.path(""), ["tick"]).success();
    let log = std::fs::read_to_string(computer.env.log_dir().join("tick.log")).unwrap();
    let messages = log
        .lines()
        .filter(|line| line.contains(" logger=instrukt_runner::transport::nats "))
        .map(|line| line.split_once(' ').unwrap().1)
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(messages, @r#"level=WARNING logger=instrukt_runner::transport::nats msg="the cluster NATS endpoint is unconfigured; cluster events use the local server" event=cluster_nats_fallback"#);
    // A cluster event is carried on the local server.
    computer.subscribe("erp.invoice.*");
    computer.tick();
    server.publish(
        EventScope::Cluster.subject(),
        "cluster-on-local",
        envelope(&computer, "cluster-on-local", "erp.invoice.paid").as_bytes(),
    );
    computer.tick();
    assert_eq!(
        (
            computer.accepted(),
            computer.reader(&server, EventScope::Cluster).position
        ),
        (1, 1)
    );
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET5
#[test]
fn a_failed_publication_retries_the_committed_occurrence_with_the_same_id() {
    let computer = Computer::new();
    let server = NatsServer::new();
    let gate = NatsGate::new(&server);
    computer.config(&server, None);
    computer.reroute(&server.url, &gate.url);
    computer.tick();
    gate.set(Rule::Refuse(EventScope::Local.subject().into()));
    computer.change();
    computer.tick();
    let (id, failure): (String, bool) = computer
        .db()
        .query_row(
            "SELECT id, publication_failure IS NOT NULL FROM events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(pending_publication(&computer) && failure);
    gate.set(Rule::Pass);
    computer.tick();
    let stream = server.messages(EventScope::Local.stream());
    assert_eq!(stream.len(), 1);
    let envelope =
        instrukt_runner::events::EventEnvelope::decode(std::str::from_utf8(&stream[0]).unwrap())
            .unwrap();
    assert_eq!(envelope.id, id);
    assert!(!pending_publication(&computer));
    // The stream stored it again, but its answer never reached the log: the
    // republication under the same identity is not stored twice.
    computer
        .db()
        .execute("UPDATE events SET publication_state = 'pending'", [])
        .unwrap();
    computer.tick();
    assert_eq!(server.messages(EventScope::Local.stream()).len(), 1);
    assert!(!pending_publication(&computer));
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET3
#[test]
fn a_configured_local_outage_does_not_reroute_to_cluster() {
    let computer = Computer::new();
    let cluster = NatsServer::new();
    let mut local = NatsServer::new();
    computer.config(&cluster, Some(&local));
    computer.tick();
    local.stop();
    computer.change();
    computer.tick();
    assert_eq!(
        (
            cluster.messages(EventScope::Local.stream()).len(),
            cluster.messages(EventScope::Cluster.stream()).len()
        ),
        (0, 0)
    );
    assert!(pending_publication(&computer));
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET4
#[test]
fn identical_scope_endpoints_are_read_once_per_consumer() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, Some(&server));
    computer.tick();
    computer.change();
    computer.tick();
    let local = computer.reader(&server, EventScope::Local);
    let cluster = computer.reader(&server, EventScope::Cluster);
    assert_eq!(
        (local.position, local.in_flight, cluster.position),
        (1, 0, 0)
    );
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET6
#[test]
fn cluster_outage_leaves_local_source_acceptance_responsive() {
    let computer = Computer::new();
    let mut cluster = NatsServer::new();
    let local = NatsServer::new();
    computer.config(&cluster, Some(&local));
    computer.subscribe("runner.upstream_changed");
    computer.tick();
    // A cluster event waits unread when the cluster endpoint stops.
    let fact = |id: &str| {
        serde_json::json!({"id":id, "type":"runner.upstream_changed", "source":computer.computer(), "subject":"commit:fork/current", "time":"2026-11-05T00:00:00Z", "data":{}, "home":"project:fork", "home_owner":"unresolved"}).to_string()
    };
    cluster.publish(
        EventScope::Cluster.subject(),
        "cluster-before-outage",
        fact("cluster-before-outage").as_bytes(),
    );
    cluster.stop();
    // Use an opaque received occurrence so S3's acceptance is the boundary;
    // subsequent runtime execution is the separate S6 contract.
    local.publish(
        EventScope::Local.subject(),
        "local-during-outage",
        fact("local-during-outage").as_bytes(),
    );
    computer.tick();
    computer.tick();
    assert_eq!(computer.accepted(), 1);
    cluster.restart();
    computer.tick();
    let reader = computer.reader(&cluster, EventScope::Cluster);
    assert_eq!(
        (computer.accepted(), reader.position, reader.in_flight),
        (2, 1, 0),
        "the restored endpoint's reader resumed from its own position"
    );
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET7
#[test]
fn independent_source_positions_are_never_compared_across_scopes() {
    let computer = Computer::new();
    let cluster = NatsServer::new();
    let local = NatsServer::new();
    computer.config(&cluster, Some(&local));
    computer.subscribe("erp.invoice.*");
    computer.tick();
    local.publish(
        EventScope::Local.subject(),
        "local",
        envelope(&computer, "local", "erp.invoice.paid").as_bytes(),
    );
    cluster.publish(
        EventScope::Cluster.subject(),
        "cluster-first",
        envelope(&computer, "cluster-first", "erp.invoice.paid").as_bytes(),
    );
    computer.tick();
    cluster.publish(
        EventScope::Cluster.subject(),
        "cluster-next",
        envelope(&computer, "cluster-next", "erp.invoice.paid").as_bytes(),
    );
    computer.tick();
    assert_eq!(computer.accepted(), 3);
    assert_eq!(
        (
            computer.reader(&local, EventScope::Local).position,
            computer.reader(&cluster, EventScope::Cluster).position
        ),
        (1, 2)
    );
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET7
#[test]
fn a_cluster_endpoint_left_out_resumes_from_its_own_position_when_named_again() {
    let computer = Computer::new();
    let former = NatsServer::new();
    let replacement = NatsServer::new();
    let local = NatsServer::new();
    computer.config(&former, Some(&local));
    computer.subscribe("erp.invoice.*");
    computer.tick();
    // An event waits on the former cluster server when the configuration
    // names another one.
    former.publish(
        EventScope::Cluster.subject(),
        "left-on-the-former",
        envelope(&computer, "left-on-the-former", "erp.invoice.paid").as_bytes(),
    );
    computer.config(&replacement, Some(&local));
    computer.tick();
    replacement.publish(
        EventScope::Cluster.subject(),
        "after-the-change",
        envelope(&computer, "after-the-change", "erp.invoice.paid").as_bytes(),
    );
    computer.tick();
    let accepted = || -> Vec<String> {
        computer
            .db()
            .prepare("SELECT event_id FROM procedure_activations ORDER BY rowid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    insta::assert_debug_snapshot!(accepted(), @r#"
        [
            "after-the-change",
        ]
        "#);
    // Named again, it is read from its own position.
    computer.config(&former, Some(&local));
    computer.tick();
    insta::assert_debug_snapshot!(accepted(), @r#"
        [
            "after-the-change",
            "left-on-the-former",
        ]
        "#);
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET8
#[test]
fn a_commands_fact_is_on_its_stream_when_the_command_finishes() {
    let crew = workflow::Crew::new();
    let project = &crew.project;
    let mut server = NatsServer::new();
    let global_path = project.env.instrukt_home().join("instrukt.yaml");
    let mut global = std::fs::read_to_string(&global_path).unwrap();
    global.push_str(&format!(
        "modules: {{events: true}}\n{}",
        server.declaration(&project.env, None)
    ));
    std::fs::write(global_path, global).unwrap();
    project.env.run(crew.root(), ["sync"]).success();
    project.create("held", "change", "Wait for a person's word.");
    project.env.run(crew.root(), ["tick"]).success();
    let publication = |name: &str| -> String {
        state_db(project)
            .query_row(
                "SELECT publication_state FROM events WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .unwrap()
    };
    project.ok(["update", "held", "--hold", "--reason", "waiting"]);
    assert_eq!(publication("runner.attention.hold_placed"), "confirmed");
    server.stop();
    project.ok(["update", "held", "--release"]);
    assert_eq!(publication("runner.attention.hold_released"), "pending");
}

fn state_db(
    project: &crate::fixtures::work::Project,
) -> instrukt_core::state_db::rusqlite::Connection {
    instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap()
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET5
#[test]
fn finalize_ready_keeps_its_stamp_and_occurrence_through_a_publication_failure() {
    let crew = workflow::Crew::new();
    let project = &crew.project;
    let mut server = NatsServer::new();
    let global_path = project.env.instrukt_home().join("instrukt.yaml");
    let mut global = std::fs::read_to_string(&global_path).unwrap();
    global.push_str(&format!(
        "modules: {{events: true}}\n{}",
        server.declaration(&project.env, None)
    ));
    std::fs::write(global_path, global).unwrap();
    project.env.run(crew.root(), ["sync"]).success();
    project.env.run(crew.root(), ["tick"]).success();
    project.create("handoff", "change", "Hand committed work to integration.");
    crew.write(
        "handoff",
        "implementation-plan",
        "Prepare the final candidate.",
    );
    crew.write("handoff", "plan-review-findings", "Approved plan.");
    crew.stamp(
        "handoff",
        &["--verdict", "approve", "--phase", "plan_review"],
    );
    crew.next("work", "handoff");
    let start = |procedure: Option<&str>| {
        let role = match procedure {
            None => "setup",
            Some("crew/procedure/finalize") => "finalizer",
            _ => "build-reviewer",
        };
        crew.worker("handoff", role, procedure)
    };
    let stamp = |worker: &serde_json::Value, flags: &[&str]| {
        project
            .env
            .instrukt(std::path::Path::new(worker["worktree"].as_str().unwrap()))
            .env(
                "T3CODE_THREAD_ID",
                worker["session"]
                    .as_str()
                    .unwrap()
                    .strip_prefix("t3:")
                    .unwrap(),
            )
            .args(["todo", "stamp", "handoff"])
            .args(flags)
            .assert()
            .success();
    };
    let setup = start(None);
    stamp(&setup, &["--role-complete"]);
    let finalizer = start(Some("crew/procedure/finalize"));
    let path = std::path::Path::new(finalizer["worktree"].as_str().unwrap());
    std::fs::write(path.join("handoff.rs"), "// ready for integration\n").unwrap();
    project.env.git(path, ["add", "handoff.rs"]);
    project.env.git(
        path,
        ["commit", "--quiet", "-m", "feat: prepare the handoff"],
    );
    project
        .env
        .git(path, ["push", "--quiet", "origin", "HEAD:handoff/work"]);
    project.repo.git(["fetch", "--quiet", "origin"]);
    stamp(&finalizer, &["--role-complete"]);
    let reviewer = start(Some("crew/procedure/review-build"));
    crew.write(
        "handoff",
        "review-findings",
        "Approve the finalized candidate.",
    );
    stamp(
        &reviewer,
        &["--verdict", "approve", "--phase", "build_review"],
    );
    crew.tier_0_skip("handoff");
    // The stamp announces its fact at once; with the server down that
    // publication fails, and the tick's too.
    server.stop();
    stamp(&finalizer, &["--finalize-ready"]);
    project.env.run(crew.root(), ["tick"]).success();
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let (id, pending, stamp_count): (String, bool, u64) = db.query_row("SELECT id, publication_state = 'pending', (SELECT count(*) FROM stamps WHERE fact = 'finalize_ready') FROM events WHERE name = 'workflow.finalized'", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
    assert!(pending);
    assert_eq!((stamp_count, crew.runtime.started_count()), (1, 3));
    server.restart();
    project.env.run(crew.root(), ["tick"]).success();
    let (confirmed, stamp_count): (bool, u64) = db.query_row("SELECT publication_state = 'confirmed', (SELECT count(*) FROM stamps WHERE fact = 'finalize_ready') FROM events WHERE id = ?1", [&id], |row| Ok((row.get(0)?,row.get(1)?))).unwrap();
    assert!(confirmed);
    assert_eq!((stamp_count, crew.runtime.started_count()), (1, 3));
    let stream = server.messages(EventScope::Local.stream());
    assert_eq!(stream.len(), 1);
    assert_eq!(
        instrukt_runner::events::EventEnvelope::decode(std::str::from_utf8(&stream[0]).unwrap())
            .unwrap()
            .id,
        id
    );
}
