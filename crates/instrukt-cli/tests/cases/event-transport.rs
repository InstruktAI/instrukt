//! Scoped source publication and recovery through instrukt tick and real
//! NATS servers.
#![allow(clippy::unwrap_used, reason = "test: failed steps fail the test")]

use crate::common;
use crate::fixtures::conversing::{Company, wait};
use crate::fixtures::event_transport as transport_support;
use crate::fixtures::webhooks::Receiver;
use crate::fixtures::workflow;
use common::nats::{
    LoopbackProxy, NatsServer, TlsTestPki, client_with_seed, localhost_probe_addrs, probe_tls_first,
};
use common::nats_proxy::{NatsGate, Rule};
use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use instrukt_runner::events::{EventEnvelope, occurrence_id};
use instrukt_runner::transport::{CONVERSATIONS_STREAM, EventScope, EventTransport};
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
fn fallback_is_reported_only_for_an_unconfigured_cluster_endpoint() {
    let computer = Computer::without_upstream(&[]);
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
    let home = Home::at_user_home(computer.env.home().into());
    let publish = |id: &str| {
        let config = Configuration::load(&home, None).unwrap();
        let transport = EventTransport::from_config(&config).unwrap();
        let fact = EventEnvelope::decode(&envelope(&computer, id, "erp.invoice.paid")).unwrap();
        transport.publish(EventScope::Cluster, &fact)
    };
    publish("cluster-on-local").unwrap();
    computer.tick();
    assert_eq!(
        (
            computer.accepted(),
            computer.reader(&server, EventScope::Cluster).position
        ),
        (1, 1)
    );

    let mut cluster = NatsServer::new();
    computer.config(&cluster, Some(&server));
    computer.tick();
    publish("explicit-cluster").unwrap();
    computer.tick();
    let position = computer.reader(&cluster, EventScope::Cluster);
    assert_eq!(position.position, 1);
    cluster.stop();
    assert!(publish("cluster-offline").is_err());
    assert_eq!(server.messages(EventScope::Cluster.stream()).len(), 1);
    server.publish(
        EventScope::Cluster.subject(),
        "not-a-fallback",
        envelope(&computer, "not-a-fallback", "erp.invoice.paid").as_bytes(),
    );
    computer.tick();
    assert_eq!(computer.accepted(), 2);
    assert_eq!(computer.reader(&server, EventScope::Cluster).position, 1);
    cluster.restart();
    assert_eq!(computer.reader(&cluster, EventScope::Cluster), position);
}

// The broker must deduplicate a retry after acceptance without confirmation.
#[test]
fn broker_refusal_and_unconfirmed_acceptance_preserve_publication_identity() {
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

// A configured local publisher must not send its pending facts to the cluster.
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
    let computer = Computer::without_upstream(&[]);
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
    assert_eq!(computer.accepted(), 2);
    assert_eq!(computer.reader(&local, EventScope::Local).position, 1);
    assert_eq!(computer.reader(&cluster, EventScope::Cluster).position, 1);

    // Each tick exits; the next process resumes both durable readers.
    cluster.publish(
        EventScope::Cluster.subject(),
        "cluster-next",
        envelope(&computer, "cluster-next", "erp.invoice.paid").as_bytes(),
    );
    computer.tick();
    assert_eq!(computer.accepted(), 3);
    assert_eq!(computer.reader(&local, EventScope::Local).position, 1);
    assert_eq!(computer.reader(&cluster, EventScope::Cluster).position, 2);
    local.publish(
        EventScope::Local.subject(),
        "local-next",
        envelope(&computer, "local-next", "erp.invoice.paid").as_bytes(),
    );
    computer.tick();
    assert_eq!(computer.accepted(), 4);
    assert_eq!(
        (
            computer.reader(&local, EventScope::Local).position,
            computer.reader(&cluster, EventScope::Cluster).position
        ),
        (2, 2)
    );
    let db = computer.db();
    let local_source = occurrence_id(&["nats", &local.url]);
    let cluster_source = occurrence_id(&["nats", &cluster.url]);
    let mut statement = db.prepare(
        "SELECT e.id,
                CASE c.source WHEN ?1 THEN 'local endpoint' WHEN ?2 THEN 'cluster endpoint' ELSE 'unexpected endpoint' END,
                c.stream, CAST(c.entry_id AS INTEGER)
         FROM event_coordinates c JOIN events e ON e.seq = c.seq ORDER BY e.id",
    ).unwrap();
    let coordinates = statement
        .query_map([local_source, cluster_source], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, u64>(3)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    insta::assert_debug_snapshot!(coordinates, @r#"
        [
            (
                "cluster-first",
                "cluster endpoint",
                "INSTRUKT_EVENTS",
                1,
            ),
            (
                "cluster-next",
                "cluster endpoint",
                "INSTRUKT_EVENTS",
                2,
            ),
            (
                "local",
                "local endpoint",
                "INSTRUKT_LOCAL",
                1,
            ),
            (
                "local-next",
                "local endpoint",
                "INSTRUKT_LOCAL",
                2,
            ),
        ]
        "#);
}

// A reader's progress belongs to its server, even when configuration changes.
#[test]
fn a_cluster_endpoint_left_out_resumes_from_its_own_position_when_named_again() {
    let computer = Computer::without_upstream(&[]);
    let former = NatsServer::new();
    let replacement = NatsServer::new();
    let local = NatsServer::new();
    computer.config(&former, Some(&local));
    computer.subscribe("erp.invoice.*");
    computer.tick();
    former.publish(
        EventScope::Cluster.subject(),
        "already-consumed",
        envelope(&computer, "already-consumed", "erp.invoice.paid").as_bytes(),
    );
    computer.tick();
    assert_eq!(computer.reader(&former, EventScope::Cluster).position, 1);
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
            "already-consumed",
            "after-the-change",
        ]
        "#);
    assert_eq!(computer.reader(&former, EventScope::Cluster).position, 1);
    // Named again, it is read from its own position.
    computer.config(&former, Some(&local));
    computer.tick();
    insta::assert_debug_snapshot!(accepted(), @r#"
        [
            "already-consumed",
            "after-the-change",
            "left-on-the-former",
        ]
        "#);
    assert_eq!(computer.reader(&former, EventScope::Cluster).position, 2);
    assert_eq!(
        computer.reader(&replacement, EventScope::Cluster).position,
        1
    );
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET8
#[test]
fn a_commands_fact_is_on_its_stream_when_the_command_finishes() {
    let crew = workflow::Crew::new();
    let project = &crew.project;
    let mut server = NatsServer::new();
    let global_path = project.env.instrukt_home().join("instrukt.yaml");
    let mut global = std::fs::read_to_string(&global_path).unwrap();
    global.push_str(&server.declaration(&project.env, None));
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
    project.ok([
        "update",
        "held",
        "--hold",
        "--reason",
        "waiting",
        "--needs-human",
        "true",
    ]);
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
    let server = NatsServer::new();
    let gate = NatsGate::new(&server);
    let global_path = project.env.instrukt_home().join("instrukt.yaml");
    let mut global = std::fs::read_to_string(&global_path).unwrap();
    let local = server.declaration(&project.env, None);
    global.push_str(&local.replace(&server.url, &gate.url));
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
    let committed_head = project.repo.git(["rev-parse", "origin/handoff/work"]);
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
    // Refuse the stamp's publication and the tick's retry without releasing
    // the server's port to another test.
    gate.set(Rule::Refuse(EventScope::Local.subject().into()));
    stamp(&finalizer, &["--finalize-ready"]);
    project.env.run(crew.root(), ["tick"]).success();
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let (id, pending, stamp_count): (String, bool, u64) = db.query_row("SELECT id, publication_state = 'pending', (SELECT count(*) FROM stamps WHERE fact = 'finalize_ready') FROM events WHERE name = 'workflow.finalized'", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
    assert!(pending);
    let unconfirmed_coordinates: u64 = db.query_row(
        "SELECT count(*) FROM event_coordinates c JOIN events e ON c.seq = e.seq WHERE e.id = ?1",
        [&id], |row| row.get(0),
    ).unwrap();
    assert_eq!(unconfirmed_coordinates, 0);
    assert_eq!((stamp_count, crew.runtime.started_count()), (1, 3));
    assert!(server.messages(EventScope::Local.stream()).is_empty());
    gate.set(Rule::Pass);
    project.env.run(crew.root(), ["tick"]).success();
    let (confirmed, stamp_count): (bool, u64) = db.query_row("SELECT publication_state = 'confirmed', (SELECT count(*) FROM stamps WHERE fact = 'finalize_ready') FROM events WHERE id = ?1", [&id], |row| Ok((row.get(0)?,row.get(1)?))).unwrap();
    assert!(confirmed);
    let (coordinate_count, reaction_activations): (u64, u64) = db.query_row(
        "SELECT (SELECT count(*) FROM event_coordinates WHERE seq = events.seq AND stream = ?2 AND entry_id = '1'), (SELECT count(*) FROM procedure_activations WHERE event_id = events.id) FROM events WHERE id = ?1",
        [&id, EventScope::Local.stream()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!((coordinate_count, reaction_activations), (1, 0));
    assert_eq!((stamp_count, crew.runtime.started_count()), (1, 3));
    project.repo.git(["fetch", "--quiet", "origin"]);
    assert_eq!(
        project.repo.git(["rev-parse", "origin/handoff/work"]),
        committed_head
    );
    let stream = server.messages(EventScope::Local.stream());
    assert_eq!(stream.len(), 1);
    assert_eq!(
        instrukt_runner::events::EventEnvelope::decode(std::str::from_utf8(&stream[0]).unwrap())
            .unwrap()
            .id,
        id
    );
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET9
#[test]
fn explicit_tls_first_cluster_verifies_cert_hostname_and_nkey_without_downgrade_or_local_fallback()
{
    // 1. Distinct per-computer NKeys (no shared seed across ingress, client, and unauthorized).
    let ingress_key = nkeys::KeyPair::new_user();
    let ingress_seed = ingress_key.seed().unwrap();
    let ingress_pub = ingress_key.public_key();

    let client_key = nkeys::KeyPair::new_user();
    let client_seed = client_key.seed().unwrap();
    let client_pub = client_key.public_key();

    let unauthorized_key = nkeys::KeyPair::new_user();
    let unauthorized_seed = unauthorized_key.seed().unwrap();

    let cluster = NatsServer::with_authorized_keys(&[&ingress_pub, &client_pub]);
    let local = NatsServer::with_authorized_keys(&[&client_pub]);

    let pki = TlsTestPki::new();
    let trusted_proxy = pki.trusted_proxy(cluster.port(), "localhost");
    let untrusted_proxy = pki.untrusted_proxy(cluster.port(), "localhost");
    let wrong_host_proxy = pki.trusted_proxy(cluster.port(), "wrong.example.test");
    let plaintext_proxy = LoopbackProxy::plaintext(cluster.port());

    // Separate ingress computer authenticated with its own distinct NKey.
    let ingress_env = common::TestEnv::new();
    let ingress_home = instrukt_core::home::Home::at_user_home(ingress_env.home().into());
    instrukt_core::config::set_secret(&ingress_home, "INSTRUKT_NATS_SEED", &ingress_seed).unwrap();
    std::fs::create_dir_all(ingress_env.instrukt_home()).unwrap();
    std::fs::write(
        ingress_env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3, disk_headroom_floor: 1}}\nticks: 'off'\nnats:\n  local: {{url: '{}'}}\n  cluster: {{url: '{}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            cluster.url,
            cluster.url
        ),
    )
    .unwrap();
    ingress_env.run(&ingress_env.path(""), ["tick"]).success();
    let ingress_machine =
        std::fs::read_to_string(ingress_env.instrukt_home().join("state/machine-id"))
            .unwrap()
            .trim()
            .to_owned();
    let receiver = Receiver::start_for_env(&ingress_env, &ingress_machine, true);

    // Client computer with its own distinct NKey, isolated plain local NATS, and per-child trust store.
    let mut client = Computer::new();
    let _t3 = crate::fixtures::t3::FakeT3::install(&mut client.env);
    client
        .env
        .set_env("SSL_CERT_FILE", pki.ca_cert_path().to_str().unwrap());
    let client_home = instrukt_core::home::Home::at_user_home(client.env.home().into());
    instrukt_core::config::set_secret(&client_home, "INSTRUKT_NATS_SEED", &client_seed).unwrap();
    let write_client_config = |cluster_url: &str| {
        std::fs::write(
            client.env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3, disk_headroom_floor: 1}}\nticks: 'off'\nnats:\n  local: {{url: '{}'}}\n  cluster: {{url: '{}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\ningress:\n  computer: '{ingress_machine}'\n  url: '{}'\n",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION,
                local.url,
                cluster_url,
                receiver.url()
            ),
        )
        .unwrap();
    };

    // 2. Verified TLS-first connection + distinct NKeys + shared MCP sign-in return.
    write_client_config(&trusted_proxy.tls_url());
    client
        .env
        .run(
            client.env.home(),
            ["install", "--module", "events", "--json"],
        )
        .success();

    let checked = client
        .env
        .run(&client.env.path(""), ["mcp", "check-ingress", "--json"])
        .success();
    let check_json: serde_json::Value =
        serde_json::from_slice(&checked.get_output().stdout).unwrap();
    assert_eq!(check_json["ok"], true);
    assert_eq!(check_json["cluster_reachable"], true);
    assert_eq!(check_json["callback_verified"], true);

    let healthy_status = client
        .env
        .run(&client.env.path(""), ["events", "status", "--json"])
        .success();
    let healthy_json: serde_json::Value =
        serde_json::from_slice(&healthy_status.get_output().stdout).unwrap();
    let readers = healthy_json["transport"].as_array().unwrap();
    assert!(
        readers
            .iter()
            .any(|r| r["scope"] == "local" && r["reachable"] == true)
    );
    assert!(
        readers
            .iter()
            .any(|r| r["scope"] == "cluster" && r["reachable"] == true)
    );
    assert_eq!(healthy_json["findings"].as_array().unwrap().len(), 0);
    assert_eq!(
        healthy_json["infrastructure"]["findings"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Local event publication works independently on local NATS and never creates cluster streams there.
    client.tick();
    client.change();
    client.tick();
    let local_client = client_with_seed(&local.url, &client_seed);
    assert_eq!(
        local_client
            .stream_info(EventScope::Local.stream())
            .unwrap()
            .unwrap()
            .state
            .messages,
        1
    );
    assert!(
        local_client
            .stream_info(EventScope::Cluster.stream())
            .unwrap()
            .is_none()
    );
    assert!(
        local_client
            .stream_info("INSTRUKT_SIGN_IN")
            .unwrap()
            .is_none()
    );

    for addr in localhost_probe_addrs(trusted_proxy.port) {
        assert!(
            probe_tls_first(addr, "localhost", pki.ca_cert_path(), &client_seed).is_ok(),
            "every loopback address ({addr}) must accept verified TLS-first connections"
        );
    }

    let normalize = |text: &str| {
        text.replace(&trusted_proxy.port.to_string(), "<PORT>")
            .replace(&untrusted_proxy.port.to_string(), "<PORT>")
            .replace(&wrong_host_proxy.port.to_string(), "<PORT>")
            .replace(&plaintext_proxy.port.to_string(), "<PORT>")
            .replace(&cluster.port().to_string(), "<PORT>")
            .replace(&client.computer(), "<MACHINE_ID>")
    };
    let normalize_addr = |text: &str, addr: std::net::SocketAddr| {
        let normalized_url = normalize(&format!("tls://{addr}"));
        normalize(text)
            .replace(&normalized_url, "tls://localhost:<PORT>")
            .replace(&addr.ip().to_string(), "localhost")
    };
    let mut failure_transcript = String::new();

    // 3. Untrusted CA rejection + install/status observability + local isolation.
    write_client_config(&untrusted_proxy.tls_url());
    let untrusted_mcp = client
        .env
        .run(&client.env.path(""), ["mcp", "check-ingress"])
        .failure();
    let untrusted_check = client
        .env
        .run(
            client.env.home(),
            ["install", "--check", "--module", "events", "--json"],
        )
        .failure();
    let untrusted_check_json: serde_json::Value =
        serde_json::from_slice(&untrusted_check.get_output().stdout).unwrap();
    assert!(
        !untrusted_check_json["findings"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let untrusted_install = client
        .env
        .run(
            client.env.home(),
            ["install", "--module", "events", "--json"],
        )
        .failure();
    let untrusted_install_json: serde_json::Value =
        serde_json::from_slice(&untrusted_install.get_output().stdout).unwrap();
    assert!(
        !untrusted_install_json["findings"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let untrusted_status = client
        .env
        .run(&client.env.path(""), ["events", "status", "--json"])
        .success();
    let untrusted_status_json: serde_json::Value =
        serde_json::from_slice(&untrusted_status.get_output().stdout).unwrap();
    let status_readers = untrusted_status_json["transport"].as_array().unwrap();
    assert!(
        status_readers
            .iter()
            .any(|r| r["scope"] == "local" && r["reachable"] == true)
    );
    assert!(
        status_readers
            .iter()
            .all(|r| r["scope"] != "cluster" || r["reachable"] == false)
    );
    assert!(
        !untrusted_status_json["findings"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Local NATS stays isolated and continues publishing local events without cluster fallback.
    client.change();
    client.tick();
    assert_eq!(
        local_client
            .stream_info(EventScope::Local.stream())
            .unwrap()
            .unwrap()
            .state
            .messages,
        2
    );
    assert!(
        local_client
            .stream_info(EventScope::Cluster.stream())
            .unwrap()
            .is_none()
    );
    assert!(
        local_client
            .stream_info("INSTRUKT_SIGN_IN")
            .unwrap()
            .is_none()
    );

    let untrusted_expected =
        normalize(&String::from_utf8_lossy(&untrusted_mcp.get_output().stderr));
    for addr in localhost_probe_addrs(untrusted_proxy.port) {
        write_client_config(&format!("tls://{addr}"));
        let per_addr = client
            .env
            .run(&client.env.path(""), ["mcp", "check-ingress"])
            .failure();
        assert_eq!(
            normalize(&String::from_utf8_lossy(&per_addr.get_output().stderr)),
            untrusted_expected,
            "every loopback address ({addr}) must reach TLS and reject the untrusted CA"
        );
    }

    failure_transcript.push_str(&format!(
        "=== untrusted-ca ===\nmcp-check-ingress:\n{}install:\n{}\ninstall-check:\n{}\nevents-status-findings:\n{}\n",
        untrusted_expected,
        normalize(&serde_json::to_string_pretty(&untrusted_install_json["findings"]).unwrap()),
        normalize(&serde_json::to_string_pretty(&untrusted_check_json["findings"]).unwrap()),
        normalize(&serde_json::to_string_pretty(&untrusted_status_json["findings"]).unwrap()),
    ));

    // 4. Hostname mismatch rejection (trusted CA, wrong SAN).
    write_client_config(&wrong_host_proxy.tls_url());
    let wrong_host_mcp = client
        .env
        .run(&client.env.path(""), ["mcp", "check-ingress"])
        .failure();
    let wrong_host_status = client
        .env
        .run(&client.env.path(""), ["events", "status", "--json"])
        .success();
    let wrong_host_json: serde_json::Value =
        serde_json::from_slice(&wrong_host_status.get_output().stdout).unwrap();
    let wrong_readers = wrong_host_json["transport"].as_array().unwrap();
    assert!(
        wrong_readers
            .iter()
            .any(|r| r["scope"] == "local" && r["reachable"] == true)
    );
    assert!(
        wrong_readers
            .iter()
            .all(|r| r["scope"] != "cluster" || r["reachable"] == false)
    );
    assert!(
        local_client
            .stream_info(EventScope::Cluster.stream())
            .unwrap()
            .is_none()
    );
    let wrong_host_expected = normalize(&String::from_utf8_lossy(
        &wrong_host_mcp.get_output().stderr,
    ));
    for addr in localhost_probe_addrs(wrong_host_proxy.port) {
        write_client_config(&format!("tls://{addr}"));
        let per_addr = client
            .env
            .run(&client.env.path(""), ["mcp", "check-ingress"])
            .failure();
        assert_eq!(
            normalize_addr(
                &String::from_utf8_lossy(&per_addr.get_output().stderr),
                addr
            ),
            wrong_host_expected,
            "every loopback address ({addr}) must reach TLS and reject the wrong hostname"
        );
    }
    failure_transcript.push_str(&format!(
        "=== hostname-mismatch ===\nmcp-check-ingress:\n{}events-status-findings:\n{}\n",
        wrong_host_expected,
        normalize(&serde_json::to_string_pretty(&wrong_host_json["findings"]).unwrap()),
    ));

    // 5. Plaintext / downgrade rejection (tls:// pointed at a plaintext NATS listener).
    write_client_config(&plaintext_proxy.tls_url());
    let plaintext_mcp = client
        .env
        .run(&client.env.path(""), ["mcp", "check-ingress"])
        .failure();
    let plaintext_status = client
        .env
        .run(&client.env.path(""), ["events", "status", "--json"])
        .success();
    let plaintext_json: serde_json::Value =
        serde_json::from_slice(&plaintext_status.get_output().stdout).unwrap();
    let plain_readers = plaintext_json["transport"].as_array().unwrap();
    assert!(
        plain_readers
            .iter()
            .any(|r| r["scope"] == "local" && r["reachable"] == true)
    );
    assert!(
        plain_readers
            .iter()
            .all(|r| r["scope"] != "cluster" || r["reachable"] == false)
    );
    client.change();
    client.tick();
    assert_eq!(
        local_client
            .stream_info(EventScope::Local.stream())
            .unwrap()
            .unwrap()
            .state
            .messages,
        3
    );
    assert!(
        local_client
            .stream_info(EventScope::Cluster.stream())
            .unwrap()
            .is_none()
    );
    let plaintext_expected =
        normalize(&String::from_utf8_lossy(&plaintext_mcp.get_output().stderr));
    for addr in localhost_probe_addrs(plaintext_proxy.port) {
        write_client_config(&format!("tls://{addr}"));
        let per_addr = client
            .env
            .run(&client.env.path(""), ["mcp", "check-ingress"])
            .failure();
        assert_eq!(
            normalize(&String::from_utf8_lossy(&per_addr.get_output().stderr)),
            plaintext_expected,
            "every loopback address ({addr}) must reach plaintext NATS and reject downgrade"
        );
    }
    failure_transcript.push_str(&format!(
        "=== plaintext-downgrade ===\nmcp-check-ingress:\n{}events-status-findings:\n{}\n",
        plaintext_expected,
        normalize(&serde_json::to_string_pretty(&plaintext_json["findings"]).unwrap()),
    ));

    // 6. Unauthorized NKey rejection through verified TLS-first proxy without seed disclosure.
    write_client_config(&trusted_proxy.tls_url());
    instrukt_core::config::set_secret(&client_home, "INSTRUKT_NATS_SEED", &unauthorized_seed)
        .unwrap();
    let unauth_mcp = client
        .env
        .run(&client.env.path(""), ["mcp", "check-ingress"])
        .failure();
    for addr in localhost_probe_addrs(trusted_proxy.port) {
        let error =
            probe_tls_first(addr, "localhost", pki.ca_cert_path(), &unauthorized_seed).unwrap_err();
        assert_eq!(
            error.kind(),
            async_nats::ConnectErrorKind::AuthorizationViolation,
            "every loopback address ({addr}) must reach TLS and reject the unauthorized NKey"
        );
    }
    failure_transcript.push_str(&format!(
        "=== unauthorized-nkey ===\nmcp-check-ingress:\n{}",
        normalize(&String::from_utf8_lossy(&unauth_mcp.get_output().stderr)),
    ));

    insta::assert_snapshot!(failure_transcript, @r#"
    === untrusted-ca ===
    mcp-check-ingress:
    instrukt: MCP server `ingress` reports a failure: the cluster NATS endpoint is not reachable locally: cannot connect to the cluster NATS server with this computer's key: IO error: invalid peer certificate: UnknownIssuer
    install:
    [
      "nats: retained reader preparation failed (the cluster messaging endpoint: cannot connect to the cluster NATS server with this computer's key: IO error: invalid peer certificate: UnknownIssuer); restore the messaging endpoints and rerun instrukt install",
      "fleet NATS: cannot connect to the cluster NATS server with this computer's key: IO error: invalid peer certificate: UnknownIssuer; let this computer's key provision and use the fleet query's stream and membership bucket on the cluster NATS endpoint, then run `instrukt install`"
    ]
    install-check:
    [
      "nats: the cluster messaging endpoint: cannot connect to the cluster NATS server with this computer's key: IO error: invalid peer certificate: UnknownIssuer",
      "fleet NATS: cannot connect to the cluster NATS server with this computer's key: IO error: invalid peer certificate: UnknownIssuer; let this computer's key provision and use the fleet query's stream and membership bucket on the cluster NATS endpoint, then run `instrukt install`"
    ]
    events-status-findings:
    [
      "NATS: the cluster messaging endpoint: cannot connect to the cluster NATS server with this computer's key: IO error: invalid peer certificate: UnknownIssuer"
    ]
    === hostname-mismatch ===
    mcp-check-ingress:
    instrukt: MCP server `ingress` reports a failure: the cluster NATS endpoint is not reachable locally: cannot connect to the cluster NATS server with this computer's key: TLS error: the certificate of "tls://localhost:<PORT>" is not valid for "localhost": it is issued for "wrong.example.test"; tls_server_name() sets the name every server is verified against
    events-status-findings:
    [
      "NATS: the cluster messaging endpoint: cannot connect to the cluster NATS server with this computer's key: TLS error: the certificate of \"tls://localhost:<PORT>\" is not valid for \"localhost\": it is issued for \"wrong.example.test\"; tls_server_name() sets the name every server is verified against"
    ]
    === plaintext-downgrade ===
    mcp-check-ingress:
    instrukt: MCP server `ingress` reports a failure: the cluster NATS endpoint is not reachable locally: cannot connect to the cluster NATS server with this computer's key: IO error: received corrupt message of type InvalidContentType
    events-status-findings:
    [
      "NATS: the cluster messaging endpoint: cannot connect to the cluster NATS server with this computer's key: IO error: received corrupt message of type InvalidContentType"
    ]
    === unauthorized-nkey ===
    mcp-check-ingress:
    instrukt: MCP server `ingress` reports a failure: the cluster NATS endpoint is not reachable locally: cannot connect to the cluster NATS server with this computer's key: authorization violation: nats: authorization violation
    "#);
}

// spec: project/instrukt/spec/feature/runner/event-transport UC-ET10
#[test]
fn an_early_conversation_message_during_runner_startup_is_retained_acknowledged_and_delivered() {
    let mut c = Company::on(common::TestEnv::new(), ", history: false", "", "");
    c.slack.direct("D1", "USTEVEN", "Did startup retain this?");
    c.start_runner();
    wait("the early incoming message is acknowledged", || {
        c.slack.acknowledged().len() == 1
    });
    assert_eq!(
        c.nats
            .as_ref()
            .unwrap()
            .messages(CONVERSATIONS_STREAM)
            .len(),
        1
    );
    let session = c.session();
    c.finish_turn(&session, 0, "Retained and answered.");
    wait("the answer is posted back to Slack", || {
        c.slack.posts_beginning("Retained and answered.") == 1
    });
}
