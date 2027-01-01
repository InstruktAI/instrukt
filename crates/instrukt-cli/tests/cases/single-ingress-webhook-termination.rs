//! Ingress provenance, cluster reach and source-scoped replay claims.
#![allow(clippy::unwrap_used, reason = "test setup and assertions")]
use crate::common;
use crate::fixtures::documented;
use crate::fixtures::event_transport as support;
use crate::fixtures::t3::FakeT3;
use crate::fixtures::webhooks as hooks;
use common::nats::NatsServer;
use hooks::{
    BODY, GITHUB, NATIVE, Receiver, SECRET, declare, events, react, refusals, status, waiting,
};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_runner::events::{EventHome, EventRef, ReferenceKind};
use instrukt_runner::transport::EventScope;
use sha2::{Digest, Sha256};
use support::Computer;

fn setup() -> (Computer, NatsServer, Receiver) {
    let computer = Computer::new();
    let nats = NatsServer::new();
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}'}, github: {verify: github, secret: '${HOOK_KEY}'}}",
    );
    let receiver = Receiver::start(&computer, &nats);
    (computer, nats, receiver)
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-1
// spec: project/instrukt/spec/feature/runner/event-transport UC-ET2
#[test]
fn a_second_computer_consumes_the_relay_from_cluster_without_a_listener() {
    let (ingress, nats, receiver) = setup();
    let local = NatsServer::new();
    let global = ingress.env.instrukt_home().join("instrukt.yaml");
    let config = std::fs::read_to_string(&global).unwrap().replace(
        &format!("  local: {{url: '{}'}}\n", nats.url),
        &format!(
            "  local: {{url: '{}'}}\n  cluster: {{url: '{}'}}\n",
            local.url, nats.url
        ),
    );
    std::fs::write(global, config).unwrap();
    ingress.tick();
    let other = Computer::new();
    other.config(&nats, None);
    other.tick();
    receiver.stores_signed(NATIVE, BODY, SECRET);
    ingress.tick();
    other.tick();
    let received = |computer: &Computer| {
        computer
            .db()
            .query_row(
                "SELECT count(*) FROM events WHERE name = 'erp.invoice.paid'",
                [],
                |row| row.get::<_, u64>(0),
            )
            .unwrap()
    };
    assert_eq!((received(&ingress), received(&other)), (1, 1));
    assert_eq!(other.accepted(), 0);
    assert_eq!(
        (
            local.messages(EventScope::Local.stream()).len(),
            local.messages(EventScope::Cluster.stream()).len(),
            waiting(&local)
        ),
        (0, 0, 0),
        "intake must bypass the configured local endpoint"
    );
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-2
#[test]
fn a_verified_fact_is_published_without_a_matching_procedure() {
    let (computer, nats, receiver) = setup();
    receiver.stores_signed(NATIVE, BODY, SECRET);
    computer.tick();
    assert_eq!(events(&nats).len(), 1);
    assert_eq!(computer.accepted(), 0);
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-3
#[test]
fn invalidly_signed_deliveries_never_become_events() {
    let (computer, nats, receiver) = setup();
    let wrong = format!("wrong-key-{}", std::process::id());
    receiver.stores_signed(NATIVE, BODY, &wrong);
    react(&computer.env);
    assert!(events(&nats).is_empty());
    assert_eq!(waiting(&nats), 0);
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-4
#[test]
fn losing_ingress_placement_withdraws_the_receiver_and_prevents_restart() {
    let (computer, _nats, mut receiver) = setup();
    receiver.stores_signed(NATIVE, BODY, SECRET);
    let global = computer.env.instrukt_home().join("instrukt.yaml");
    let config = std::fs::read_to_string(&global)
        .unwrap()
        .replace(&computer.computer(), "abcdef0123456789");
    std::fs::write(global, config).unwrap();
    support::until(|| receiver.exited());
    assert!(std::net::TcpStream::connect(receiver.url().strip_prefix("http://").unwrap()).is_err());
    let error = receiver.restart_refusal(&computer);
    insta::assert_snapshot!("wrong-ingress", error);
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-5
#[test]
fn one_receiver_verifies_multiple_project_protocols_with_isolated_claims() {
    let (computer, nats, receiver) = setup();
    let other = documented::project(&computer.env, "other", &[]);
    documented::sync(&computer.env, &other);
    other.write("instrukt.yaml", &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: other\nwebhooks: {{erp: {{verify: native, secret: '${{HOOK_KEY}}'}}, github: {{verify: github, secret: '${{HOOK_KEY}}'}}}}\n"));
    other.write(".env", &format!("HOOK_KEY={SECRET}\n"));
    for route in [NATIVE, "/hooks/inbound/project/other/erp"] {
        assert_eq!(receiver.signed(route, BODY, SECRET, &[]).0, 202);
        assert_eq!(receiver.signed(route, BODY, SECRET, &[]).0, 202);
    }
    for route in [GITHUB, "/hooks/inbound/project/other/github"] {
        assert_eq!(
            receiver
                .signed(route, b"{}", SECRET, &[("X-GitHub-Delivery", "one-id")])
                .0,
            202
        );
        assert_eq!(
            receiver
                .signed(route, b"{}", SECRET, &[("X-GitHub-Delivery", "one-id")])
                .0,
            202
        );
    }
    react(&computer.env);
    assert_eq!(events(&nats).len(), 4);
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-6
#[test]
fn relayed_envelope_retains_ingress_origin_subject_time_and_data() {
    let (computer, nats, receiver) = setup();
    receiver.stores_signed(NATIVE, BODY, SECRET);
    react(&computer.env);
    let event = events(&nats).remove(0);
    assert_eq!(event.source, computer.computer());
    assert_eq!(
        event.home,
        EventHome::Project(instrukt_core::ids::ProjectSlug::parse("fork").unwrap())
    );
    assert_eq!(
        event.subject,
        EventRef::new(ReferenceKind::InboundSource, "erp:project:fork").unwrap()
    );
    assert!(!event.id.is_empty());
    assert!(event.time.timestamp() <= jiff::Timestamp::now());
    let wrapper: serde_json::Value = serde_json::from_slice(BODY).unwrap();
    assert_eq!(event.data, wrapper["payload"].as_object().unwrap().clone());
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-7
#[test]
fn an_unregistered_external_type_activates_through_the_retained_consumer_only() {
    let (computer, _nats, receiver) = setup();
    computer.subscribe("erp.invoice.*");
    receiver.stores_signed(NATIVE, BODY, SECRET);
    assert_eq!(computer.accepted(), 0);
    computer.tick();
    assert_eq!(computer.accepted(), 1);
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-8
#[test]
fn session_headers_supply_no_attribution_to_an_external_fact() {
    let (computer, nats, receiver) = setup();
    assert_eq!(
        receiver
            .signed(
                NATIVE,
                BODY,
                SECRET,
                &[("X-Session-Id", "spoof"), ("X-Caller", "session:spoof")]
            )
            .0,
        202
    );
    react(&computer.env);
    let event = events(&nats).remove(0);
    assert!(event.related.is_empty());
    assert!(event.causationid.is_none());
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-10
#[test]
fn provider_looking_native_names_never_get_github_treatment() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{github: {verify: native, secret: '${HOOK_KEY}'}}",
    );
    assert_eq!(
        receiver
            .request(
                "POST",
                GITHUB,
                br#"{"name":"push","payload":{}}"#,
                &[(
                    "X-Hook-Signature",
                    &hooks::signature(br#"{"name":"push","payload":{}}"#, SECRET)
                )]
            )
            .0,
        202
    );
    computer.subscribe("github.push");
    computer.tick();
    let event = events(&nats).remove(0);
    assert_eq!(computer.accepted(), 1);
    assert!(instrukt_runner::webhooks::github_view(&event).is_none());
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-11
#[test]
fn verification_schemes_keep_identical_facts_and_their_claims_distinct() {
    let (computer, nats, receiver) = setup();
    let body = br#"{"name":"push","payload":{}}"#;
    declare(
        &computer,
        "{github: {verify: native, secret: '${HOOK_KEY}'}}",
    );
    assert_eq!(
        receiver
            .request(
                "POST",
                GITHUB,
                body,
                &[("X-Hook-Signature", &hooks::signature(body, SECRET))]
            )
            .0,
        202
    );
    react(&computer.env);
    declare(
        &computer,
        "{github: {verify: github, secret: '${HOOK_KEY}'}}",
    );
    // Match the native digest identity so only the scheme separates the claims.
    let delivery = hex::encode(Sha256::digest(body));
    assert_eq!(
        receiver
            .signed(
                GITHUB,
                b"{}",
                SECRET,
                &[("X-GitHub-Event", "push"), ("X-GitHub-Delivery", &delivery)]
            )
            .0,
        202
    );
    react(&computer.env);
    let events = events(&nats);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].data, events[1].data);
    assert_eq!(events[0].event_type, events[1].event_type);
    assert_eq!(events[0].subject, events[1].subject);
    assert_ne!(events[0].extensions, events[1].extensions);
    assert_ne!(events[0].id, events[1].id);
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-12
#[test]
fn another_computer_verifies_and_reacts_while_the_server_holds_nothing() {
    let server = Computer::bare();
    let nats = NatsServer::new();
    let receiver = Receiver::start(&server, &nats);
    // The other computer holds the project, its source and secret, its
    // published procedure and a chosen runtime.
    let other = Computer::without_upstream(&[]);
    declare(&other, "{erp: {verify: native, secret: '${HOOK_KEY}'}}");
    hooks::split(&server, &other, &nats);
    let runtime = FakeT3::create(&other.env);
    other.subscribe("erp.invoice.*");
    let (server_id, other_id) = (server.computer(), other.computer());
    let shown = status(&other)["ingress"].clone();
    assert_eq!(shown["computer"], server_id.as_str());
    assert_eq!(shown["reactions"], other_id.as_str());
    // The server is valid as it is, and has no verdicts to show.
    server
        .env
        .run(&server.env.path(""), ["config", "validate", "--global"])
        .success();
    assert!(status(&server).get("webhooks").is_none());

    receiver.stores_signed(NATIVE, BODY, SECRET);
    server.tick();
    assert!(events(&nats).is_empty());
    other.tick();
    let published = events(&nats);
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].source, server_id);
    assert_eq!(server.accepted(), 0);
    assert_eq!(other.accepted(), 1);
    let threads = runtime.threads();
    assert_eq!(threads.len(), 1);
    assert_eq!(
        runtime.folder(&threads[0]).canonicalize().unwrap(),
        other.project.path().canonicalize().unwrap()
    );
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-13
#[test]
fn a_delivery_waits_for_a_reacting_computer_that_is_away() {
    let (server, nats, receiver) = setup();
    let other = Computer::without_upstream(&[]);
    hooks::split(&server, &other, &nats);
    receiver.stores_signed(NATIVE, BODY, SECRET);
    assert_eq!(waiting(&nats), 1);
    declare(&other, "{erp: {verify: native, secret: '${HOOK_KEY}'}}");
    let _runner = support::Running::start(&other);
    support::until(|| events(&nats).len() == 1);
    support::until(|| waiting(&nats) == 0);
}

// spec: project/instrukt/spec/feature/runner/single-ingress-webhook-termination UC-SIT-14
#[test]
fn a_stranger_learns_nothing_about_homes_from_the_answers() {
    let (computer, nats, receiver) = setup();
    let answers = [
        NATIVE,
        "/hooks/inbound/project/fork/undeclared",
        "/hooks/inbound/project/absent/erp",
        "/hooks/inbound/company/absent/erp",
    ]
    .map(|route| receiver.request("POST", route, BODY, &[]));
    assert!(answers.iter().all(|answer| *answer == answers[0]));
    react(&computer.env);
    assert!(events(&nats).is_empty());
    assert_eq!(refusals(&computer).len(), 4);
}
