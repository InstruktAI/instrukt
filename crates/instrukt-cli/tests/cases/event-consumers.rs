//! Retained reader progress, selection and parking through the real CLI and
//! NATS.
#![allow(clippy::unwrap_used, reason = "test: failed steps fail the test")]

use crate::common;
use crate::fixtures::documented;
use crate::fixtures::event_transport as support;
use common::nats::NatsServer;
use common::nats_proxy::{NatsGate, Rule};
use instrukt_runner::consumers::MAX_HANDLING_ATTEMPTS;
use instrukt_runner::events::EventEnvelope;
use instrukt_runner::transport::EventScope;
use serde_json::json;
use support::Computer;

fn event(computer: &Computer, id: &str, name: &str) -> EventEnvelope {
    serde_json::from_value(json!({
        "id": id, "type": name, "source": computer.computer(), "subject": "todo:sample",
        "time": "2026-11-05T00:00:00Z", "data": {}, "home": "project:fork", "home_owner": "unresolved"
    })).unwrap()
}

/// Publishes `envelope` to `scope`'s stream under its occurrence ID, as a
/// producer does.
fn publish(server: &NatsServer, scope: EventScope, envelope: &EventEnvelope) -> u64 {
    server.publish(
        scope.subject(),
        &envelope.id,
        envelope.encode().unwrap().as_bytes(),
    )
}

fn append(server: &NatsServer, envelope: &EventEnvelope) -> u64 {
    publish(server, EventScope::Local, envelope)
}

/// Messages delivered to this computer's local reader and not yet settled.
fn pending(server: &NatsServer, computer: &Computer) -> u64 {
    computer.reader(server, EventScope::Local).in_flight
}

/// The dead-letter records of `scope`'s stream on `server`.
fn dead_letters(server: &NatsServer, scope: EventScope) -> Vec<serde_json::Value> {
    server
        .messages(scope.dead_letters())
        .iter()
        .map(|record| serde_json::from_slice(record).unwrap())
        .collect()
}

/// Logged events named `name`, each with its publication state.
fn logged(computer: &Computer, name: &str) -> Vec<Option<String>> {
    computer
        .db()
        .prepare("SELECT publication_state FROM events WHERE name = ?1 ORDER BY seq")
        .unwrap()
        .query_map([name], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC2
#[test]
fn two_entries_for_one_occurrence_accept_only_one_activation() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    let envelope = event(&computer, "one-occurrence", "erp.invoice.paid");
    append(&server, &envelope);
    computer.tick();
    // The repeat is dropped by the stream: the reader never sees it.
    append(&server, &envelope);
    computer.tick();
    assert_eq!(
        (
            computer.accepted(),
            server.messages(EventScope::Local.stream()).len(),
            pending(&server, &computer)
        ),
        (1, 1, 0)
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC2
#[test]
fn a_repeat_outside_the_duplicate_window_is_handled_again_without_a_second_activation() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    let envelope = event(&computer, "one-occurrence", "erp.invoice.paid");
    append(&server, &envelope);
    computer.tick();
    // A repeat the stream no longer remembers reaches the reader again.
    server.publish(
        EventScope::Local.subject(),
        "forgotten-identity",
        envelope.encode().unwrap().as_bytes(),
    );
    computer.tick();
    let reader = computer.reader(&server, EventScope::Local);
    assert_eq!((reader.position, reader.in_flight), (2, 0));
    assert_eq!(
        computer.accepted(),
        1,
        "the keyed reaction's own idempotency remains independent of the duplicate window"
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC4
#[test]
fn a_foreign_computer_occurrence_is_settled_without_activation() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    let mut envelope = event(&computer, "foreign-occurrence", "erp.invoice.paid");
    envelope.source = "another-computer".into();
    append(&server, &envelope);
    computer.tick();
    assert_eq!((computer.accepted(), pending(&server, &computer)), (0, 0));
    // An occurrence this computer emitted that no procedure subscribes to
    // is handed to the reaction and settles with no activation.
    append(
        &server,
        &event(&computer, "own-occurrence", "erp.order.placed"),
    );
    computer.tick();
    let reader = computer.reader(&server, EventScope::Local);
    assert_eq!(
        (computer.accepted(), reader.in_flight, reader.position),
        (0, 0, 2)
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC5
#[test]
fn a_whole_segment_prefix_accepts_deeper_vocabulary() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    append(&server, &event(&computer, "paid", "erp.invoice.paid"));
    append(
        &server,
        &event(&computer, "reminded", "erp.invoice.overdue.reminded"),
    );
    // The prefix's parent and a neighbouring branch are not selected.
    append(&server, &event(&computer, "parent", "erp.invoice"));
    append(&server, &event(&computer, "neighbor", "erp.invoices.paid"));
    computer.tick();
    assert_eq!((computer.accepted(), pending(&server, &computer)), (2, 0));
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC7
#[test]
fn opaque_payload_instructions_cannot_select_a_different_reaction() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    let ordinary = event(&computer, "ordinary", "erp.invoice.paid");
    let mut opaque = event(&computer, "opaque", "erp.invoice.paid");
    opaque.data.insert(
        "instructions".into(),
        json!({"home": "none", "type": "ignore.all", "skip": true}),
    );
    append(&server, &ordinary);
    append(&server, &opaque);
    computer.tick();
    assert_eq!(
        (
            computer.accepted(),
            computer.reader(&server, EventScope::Local).position
        ),
        (2, 2)
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn malformed_entries_are_parked_with_evidence_before_later_entries_proceed() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    server.publish(EventScope::Local.subject(), "malformed", &[0, 255, 128]);
    append(&server, &event(&computer, "later", "erp.invoice.paid"));
    computer.tick();
    assert_eq!(computer.accepted(), 0);
    computer.tick();
    assert_eq!(computer.accepted(), 0);
    computer.tick();
    assert_eq!((computer.accepted(), pending(&server, &computer)), (1, 0));
    let dead = dead_letters(&server, EventScope::Local);
    assert_eq!(dead.len(), 2);
    for record in &dead {
        assert_eq!(
            record["attempt_count"].as_u64().unwrap(),
            u64::from(MAX_HANDLING_ATTEMPTS)
        );
        assert_eq!(
            record["original_envelope"]["raw_payload"],
            json!([0, 255, 128])
        );
    }
    let machine_id = computer.computer();
    let cli_output = computer
        .env
        .run(&computer.env.path(""), ["events", "dead-letters", "--json"])
        .success();
    let mut cli_dead_letters: Vec<serde_json::Value> =
        serde_json::from_slice(&cli_output.get_output().stdout).unwrap();
    cli_dead_letters.sort_by(|a, b| a["consumer"].as_str().cmp(&b["consumer"].as_str()));
    for record in &mut cli_dead_letters {
        let obj = record.as_object_mut().unwrap();
        let consumer_id = obj["consumer_id"]
            .as_str()
            .unwrap()
            .replace(&machine_id, "<MACHINE_ID>");
        obj.insert("consumer_id".into(), json!(consumer_id));
        obj.insert("dead_letter_id".into(), json!("<SEQ>"));
        obj.insert("first_attempt_at".into(), json!("<TIME>"));
        obj.insert("last_attempt_at".into(), json!("<TIME>"));
        obj.insert("source".into(), json!("<SOURCE>"));
        obj.insert("transport_source".into(), json!("<SOURCE>"));
    }
    insta::assert_json_snapshot!("malformed-entry-dead-letters-cli", cli_dead_letters);
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC9
#[test]
fn a_retained_group_catches_up_after_downtime() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    append(
        &server,
        &event(&computer, "during-downtime", "erp.invoice.paid"),
    );
    computer.tick();
    assert_eq!((computer.accepted(), pending(&server, &computer)), (1, 0));
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC10
#[test]
fn a_new_group_starts_at_the_present_without_replaying_old_entries() {
    let computer = Computer::new();
    let server = NatsServer::new();
    // Another computer on the same server prepares the stream first.
    let earlier = Computer::new();
    earlier.config(&server, None);
    earlier.tick();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    let stale = json!({"id":"old", "type":"erp.invoice.paid", "source":"old-source", "subject":"todo:sample", "time":"2026-11-05T00:00:00Z", "data":{}, "home":"project:fork", "home_owner":"unresolved"});
    server.publish(
        EventScope::Local.subject(),
        "old",
        stale.to_string().as_bytes(),
    );
    computer.tick();
    let read: u64 = computer
        .db()
        .query_row("SELECT count(*) FROM events WHERE id = 'old'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(read, 0);
    append(&server, &event(&computer, "new", "erp.invoice.paid"));
    computer.tick();
    assert_eq!(computer.accepted(), 1);
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC3
#[test]
fn an_unconfirmed_acknowledgement_offers_the_message_again_without_a_second_acceptance() {
    let computer = Computer::new();
    let server = NatsServer::new();
    let gate = NatsGate::new(&server);
    computer.config(&server, None);
    computer.reroute(&server.url, &gate.url);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    append(
        &server,
        &event(&computer, "unconfirmed-ack", "erp.invoice.paid"),
    );
    // The reaction's effect is accepted, but its acknowledgement does not
    // reach the server: the message is offered again.
    gate.set(Rule::NakNextAckFor(computer.group()));
    computer.tick();
    let reader = computer.reader(&server, EventScope::Local);
    assert_eq!(
        (
            computer.accepted(),
            reader.deliveries,
            reader.position,
            reader.in_flight
        ),
        (1, 2, 1, 0)
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn a_message_whose_attempts_ran_out_without_an_outcome_is_parked_from_the_servers_notice() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    append(&server, &event(&computer, "no-outcome", "erp.invoice.paid"));
    server.exhaust(
        EventScope::Local.stream(),
        &computer.group(),
        MAX_HANDLING_ATTEMPTS,
    );
    // No later message follows it: the server's notice names it.
    common::wait_until(
        "the message is parked from the server's notice",
        std::time::Duration::from_secs(20),
        || {
            computer.tick();
            !dead_letters(&server, EventScope::Local).is_empty()
        },
    );
    let parked = dead_letters(&server, EventScope::Local);
    assert_eq!(
        (
            parked.len(),
            parked[0]["failure"].as_str(),
            parked[0]["original_envelope"]["id"].as_str(),
            computer.accepted()
        ),
        (
            1,
            Some("attempts ran out without an outcome"),
            Some("no-outcome"),
            0
        )
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn later_work_waits_until_a_message_whose_attempts_ran_out_is_parked() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    append(&server, &event(&computer, "unparked", "erp.invoice.paid"));
    append(&server, &event(&computer, "later", "erp.invoice.paid"));
    // Its attempts ran out and nothing parked it.
    server.exhaust(
        EventScope::Local.stream(),
        &computer.group(),
        MAX_HANDLING_ATTEMPTS,
    );
    computer.tick();
    let parked = dead_letters(&server, EventScope::Local);
    assert_eq!(
        (parked.len(), parked[0]["original_entry_id"].as_str()),
        (1, Some("1"))
    );
    // The park was recorded before the later message was read.
    let order: Vec<String> = computer
        .db()
        .prepare("SELECT name FROM events WHERE name = 'instrukt.system.event.dead_lettered' OR id = 'later' ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        order,
        ["instrukt.system.event.dead_lettered", "erp.invoice.paid"]
    );
    assert_eq!(computer.accepted(), 1);
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn a_dead_letter_is_announced_as_a_recorded_fact_once_its_endpoint_returns() {
    let computer = Computer::new();
    let cluster = NatsServer::new();
    let mut local = NatsServer::new();
    computer.config(&cluster, Some(&local));
    computer.subscribe("erp.invoice.*");
    computer.tick();
    cluster.publish(EventScope::Cluster.subject(), "malformed", b"malformed");
    publish(
        &cluster,
        EventScope::Cluster,
        &event(&computer, "later", "erp.invoice.paid"),
    );
    computer.tick();
    computer.tick();
    // The local endpoint cannot take the announcement when the entry is parked.
    local.stop();
    computer.tick();
    let cluster_reader = computer.reader(&cluster, EventScope::Cluster);
    assert_eq!(
        (
            dead_letters(&cluster, EventScope::Cluster).len(),
            cluster_reader.in_flight,
            computer.accepted()
        ),
        (1, 0, 1)
    );
    assert_eq!(
        logged(&computer, "instrukt.system.event.dead_lettered"),
        [Some("pending".to_owned())]
    );
    // Once the local endpoint returns, the announcement is published once.
    local.restart();
    computer.tick();
    computer.tick();
    assert_eq!(
        logged(&computer, "instrukt.system.event.dead_lettered"),
        [Some("confirmed".to_owned())]
    );
    let announcements = local
        .messages(EventScope::Local.stream())
        .iter()
        .filter(|message| String::from_utf8_lossy(message).contains("dead_lettered"))
        .count();
    assert_eq!(
        (
            dead_letters(&cluster, EventScope::Cluster).len(),
            announcements
        ),
        (1, 1)
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC9
#[test]
fn a_discarded_message_is_recorded_as_loss_instead_of_success() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    let lost = append(&server, &event(&computer, "trimmed", "erp.invoice.paid"));
    server.discard(EventScope::Local.stream(), lost);
    append(&server, &event(&computer, "kept", "erp.invoice.paid"));
    computer.tick();
    let loss: String = computer
        .db()
        .query_row(
            "SELECT payload FROM events WHERE name = 'instrukt.system.event.lost'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let loss: serde_json::Value = serde_json::from_str(&loss).unwrap();
    assert_eq!(
        (loss["first_lost"].as_str(), loss["last_lost"].as_str()),
        (Some("1"), Some("1"))
    );
    let handled: u64 = computer
        .db()
        .query_row(
            "SELECT count(*) FROM procedure_activations WHERE event_id = 'trimmed'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!((handled, computer.accepted()), (0, 1));
    // A loss claims no attempts: it is no dead letter.
    assert!(dead_letters(&server, EventScope::Local).is_empty());
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC1
#[test]
fn a_failing_computer_group_does_not_stall_another_computers_group() {
    let failing = Computer::new();
    let responsive = Computer::new();
    let server = NatsServer::new();
    failing.config(&server, None);
    responsive.config(&server, None);
    failing.subscribe("erp.invoice.*");
    responsive.subscribe("erp.invoice.*");
    failing.tick();
    responsive.tick();
    std::fs::write(
        failing.env.instrukt_home().join("state/index.yaml"),
        "invalid: [",
    )
    .unwrap();
    append(
        &server,
        &event(&failing, "failing-occurrence", "erp.invoice.paid"),
    );
    append(
        &server,
        &event(&responsive, "responsive-occurrence", "erp.invoice.paid"),
    );
    failing.tick();
    responsive.tick();
    assert_eq!((failing.accepted(), pending(&server, &failing)), (0, 1));
    assert_eq!(
        (responsive.accepted(), pending(&server, &responsive)),
        (1, 0)
    );
    assert_ne!(failing.group(), responsive.group());
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC6
#[test]
fn an_embedded_wildcard_cannot_be_published_as_a_subscription() {
    let computer = Computer::new();
    computer.project.write(
        "docs/domain/reactions/procedure/respond.md",
        &documented::snippet(
            "procedure",
            "Respond",
            "Select facts.",
            "role: responder\nsubscription_home: project\nsubscriptions: ['erp.*.paid']\n",
            &[],
            "Respond.\n",
        ),
    );
    computer
        .project
        .commit("docs: declare an invalid subscription");
    let rejected = computer
        .env
        .run(computer.project.path(), ["sync"])
        .failure();
    let validation = computer
        .env
        .run(computer.project.path(), ["docs", "validate"])
        .failure();
    let text = format!(
        "{}{}{}",
        String::from_utf8_lossy(&validation.get_output().stdout),
        String::from_utf8_lossy(&validation.get_output().stderr),
        String::from_utf8_lossy(&rejected.get_output().stderr)
    )
    .replace(&computer.project.path().display().to_string(), "[PROJECT]")
    .replace(&computer.project.head(), "[SHA]");
    insta::assert_snapshot!(text);
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn an_incomplete_index_retries_then_parks_the_event() {
    let computer = Computer::new();
    let cluster = NatsServer::new();
    let local = NatsServer::new();
    computer.config(&cluster, Some(&local));
    computer.subscribe("erp.invoice.*");
    computer.tick();
    std::fs::write(
        computer.env.instrukt_home().join("state/index.yaml"),
        "schema_version: 2\n",
    )
    .unwrap();
    publish(
        &cluster,
        EventScope::Cluster,
        &event(&computer, "paid", "erp.invoice.paid"),
    );
    computer.tick();
    let cluster_pending = || computer.reader(&cluster, EventScope::Cluster).in_flight;
    assert_eq!(cluster_pending(), 1);
    assert_eq!(computer.accepted(), 0);
    for _ in 1..MAX_HANDLING_ATTEMPTS {
        computer.tick();
    }
    assert_eq!(cluster_pending(), 0);
    let parked = dead_letters(&cluster, EventScope::Cluster);
    let failure = parked[0]["failure"].as_str().unwrap();
    assert!(failure.contains("missing field `snippets`"), "{failure}");
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn an_unreachable_local_endpoint_does_not_delay_cluster_work_after_parking() {
    let computer = Computer::new();
    let cluster = NatsServer::new();
    let mut local = NatsServer::new();
    computer.config(&cluster, Some(&local));
    computer.subscribe("erp.invoice.*");
    computer.tick();
    cluster.publish(EventScope::Cluster.subject(), "malformed", b"malformed");
    publish(
        &cluster,
        EventScope::Cluster,
        &event(&computer, "later", "erp.invoice.paid"),
    );
    for _ in 1..MAX_HANDLING_ATTEMPTS {
        computer.tick();
    }
    local.stop();
    let _running = support::Running::start(&computer);
    common::wait_until(
        "the later cluster event is accepted while the local endpoint is down",
        std::time::Duration::from_secs(20),
        || {
            computer.accepted() == 1
                && computer.reader(&cluster, EventScope::Cluster).in_flight == 0
        },
    );
    assert_eq!(
        logged(&computer, "instrukt.system.event.dead_lettered"),
        [Some("pending".to_owned())]
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn a_parked_announcement_is_not_announced_again() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    std::fs::write(
        computer.env.instrukt_home().join("state/index.yaml"),
        "schema_version: 99\nsnippets: []\n",
    )
    .unwrap();
    append(
        &server,
        &event(
            &computer,
            "failed-announcement",
            "instrukt.system.event.dead_lettered",
        ),
    );
    for _ in 0..MAX_HANDLING_ATTEMPTS {
        computer.tick();
    }
    assert_eq!(dead_letters(&server, EventScope::Local).len(), 1);
    // Only the received announcement is logged: none is recorded for it.
    assert_eq!(
        logged(&computer, "instrukt.system.event.dead_lettered"),
        [None]
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn a_null_snippet_list_leaves_a_matching_event_pending_for_retry() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    std::fs::write(
        computer.env.instrukt_home().join("state/index.yaml"),
        "schema_version: 2\nsnippets:\n",
    )
    .unwrap();
    append(&server, &event(&computer, "paid", "erp.invoice.paid"));
    computer.tick();
    assert_eq!(pending(&server, &computer), 1);
    assert!(
        computer.consumers_status()["subscriptions"]["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty())
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC13
#[test]
fn docs_get_reports_why_a_requested_published_entry_was_dropped() {
    let computer = Computer::new();
    computer.subscribe("erp.invoice.*");
    let path = computer.env.instrukt_home().join("state/index.yaml");
    let mut index: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let id = "reactions/procedure/respond";
    let entry = index["snippets"]
        .as_sequence_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["id"].as_str() == Some(id))
        .unwrap();
    entry.as_mapping_mut().unwrap().remove("description");
    std::fs::write(&path, serde_yaml_ng::to_string(&index).unwrap()).unwrap();

    let shown = computer
        .env
        .run(
            computer.project.path(),
            ["docs", "get", id, "reactions/procedure/unknown"],
        )
        .failure();
    let error = String::from_utf8_lossy(&shown.get_output().stderr);
    assert!(
        error.contains("unknown snippet id: reactions/procedure/unknown"),
        "{error}"
    );
    assert!(
        error.contains(id) && error.contains("missing field `description`"),
        "{error}"
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC14
#[test]
fn keyed_delivery_runs_distinct_keys_concurrently_serializes_same_key_fifo_and_yields_on_backoff() {
    use std::collections::HashMap;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use instrukt_core::config::Configuration;
    use instrukt_core::home::Home;
    use instrukt_runner::consumers::{
        DeliveryMode, KeyedConsumerConfig, KeyedConsumerRuntime, KeyedDelivery, KeyedHandler,
        KeyedOutcome,
    };
    use instrukt_runner::state::RunnerState;
    use instrukt_runner::transport::{CONVERSATIONS_STREAM, CONVERSATIONS_SUBJECT, EventTransport};
    use tokio::sync::{Notify, watch};

    type AttemptGates = HashMap<(String, u64), Arc<Notify>>;

    struct TestKeyedHandler {
        events: Arc<Mutex<Vec<(String, String, u64)>>>,
        gates: Arc<Mutex<AttemptGates>>,
        entered: Arc<Mutex<Vec<String>>>,
        retry_once_id: String,
        retried: Arc<Mutex<bool>>,
    }

    impl KeyedHandler for TestKeyedHandler {
        fn key(&self, payload: &[u8]) -> Result<String, String> {
            let value: serde_json::Value =
                serde_json::from_slice(payload).map_err(|err| err.to_string())?;
            value["key"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "missing key".to_owned())
        }

        fn handle(
            &self,
            delivery: KeyedDelivery,
            _shutdown: watch::Receiver<bool>,
        ) -> Pin<Box<dyn Future<Output = KeyedOutcome> + Send + '_>> {
            Box::pin(async move {
                let value: serde_json::Value = serde_json::from_slice(&delivery.payload).unwrap();
                let key = value["key"].as_str().unwrap().to_owned();
                let id = value["id"].as_str().unwrap().to_owned();
                self.entered.lock().unwrap().push(id.clone());
                let gate = self
                    .gates
                    .lock()
                    .unwrap()
                    .get(&(id.clone(), delivery.delivered))
                    .cloned();
                if let Some(gate) = gate {
                    gate.notified().await;
                }
                self.events
                    .lock()
                    .unwrap()
                    .push((key, id.clone(), delivery.delivered));
                if id == self.retry_once_id {
                    let mut retried = self.retried.lock().unwrap();
                    if !*retried {
                        *retried = true;
                        return KeyedOutcome::RetryAfter(Duration::from_secs(120));
                    }
                }
                KeyedOutcome::Ack
            })
        }

        fn on_exhausted(&self, _payload: &[u8], _failure: &str) {}
    }

    let env = common::TestEnv::new();
    let server = NatsServer::new();
    let home = Home::at_user_home(env.home().into());
    std::fs::create_dir_all(home.state_dir()).unwrap();
    let nats_decl = server.declaration(&env, None);
    std::fs::write(
        home.root().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n{nats_decl}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let cfg = Configuration::load(&home, None).unwrap();
    let mut config = KeyedConsumerConfig::conversations();
    assert!(matches!(config.mode(), DeliveryMode::Keyed { .. }));
    config.ack_wait = Duration::from_secs(3);
    config.controlled_clock = true;

    let clock_now = Arc::new(Mutex::new(
        "2030-01-01T00:00:00Z".parse::<jiff::Timestamp>().unwrap(),
    ));
    let clock_reader = Arc::clone(&clock_now);
    let clock: Arc<dyn Fn() -> jiff::Timestamp + Send + Sync> =
        Arc::new(move || *clock_reader.lock().unwrap());

    let events = Arc::new(Mutex::new(Vec::new()));
    let entered = Arc::new(Mutex::new(Vec::new()));
    let gate_a1 = Arc::new(Notify::new());
    let gate_a3 = Arc::new(Notify::new());
    let mut gates = HashMap::new();
    gates.insert(("a1".to_owned(), 1), Arc::clone(&gate_a1));
    gates.insert(("a3".to_owned(), 1), Arc::clone(&gate_a3));
    let handler: Arc<dyn KeyedHandler> = Arc::new(TestKeyedHandler {
        events: Arc::clone(&events),
        gates: Arc::new(Mutex::new(gates)),
        entered: Arc::clone(&entered),
        retry_once_id: "a3".to_owned(),
        retried: Arc::new(Mutex::new(false)),
    });

    let transport = Arc::new(EventTransport::from_config(&cfg).unwrap());
    let consumer = KeyedConsumerRuntime::new(
        RunnerState::new(&home),
        transport,
        "test-computer",
        config,
        handler,
    )
    .unwrap();
    consumer.prepare().unwrap();
    let handle = consumer.start(clock).unwrap();

    let publish = |id: &str, key: &str| {
        let payload = serde_json::json!({ "id": id, "key": key }).to_string();
        server.publish(CONVERSATIONS_SUBJECT, id, payload.as_bytes());
    };

    // 1. Slow key A (a1) does not block distinct key B (b1), while same-key a2
    // waits in FIFO order without burning max_deliver.
    publish("a1", "key-a");
    common::wait_until("a1 enters handler", Duration::from_secs(10), || {
        entered.lock().unwrap().iter().any(|id| id == "a1")
    });
    publish("a2", "key-a");
    publish("b1", "key-b");
    common::wait_until(
        "b1 completes while a1 is blocked",
        Duration::from_secs(10),
        || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|(k, id, _)| k == "key-b" && id == "b1")
        },
    );
    assert!(
        !entered.lock().unwrap().iter().any(|id| id == "a2"),
        "a2 must stay queued behind active a1 on key-a"
    );

    gate_a1.notify_one();
    common::wait_until(
        "a1 and a2 settle in FIFO order",
        Duration::from_secs(10),
        || events.lock().unwrap().iter().any(|(_, id, _)| id == "a2"),
    );
    {
        let log = events.lock().unwrap();
        let pos_a1 = log.iter().position(|(_, id, _)| id == "a1").unwrap();
        let pos_a2 = log.iter().position(|(_, id, _)| id == "a2").unwrap();
        assert!(pos_a1 < pos_a2, "a1 must finish before a2: {log:?}");
        assert_eq!(
            log[pos_a2].2, 1,
            "queued a2 must not burn delivery attempts while waiting on key-a"
        );
    }

    // 2. When a3 enters delayed RetryAfter backoff, key-a's slot releases
    // immediately so queued ready a4 completes ahead of a3's redelivery
    // (driven deterministically via the controlled clock, no wall-clock race).
    publish("a3", "key-a");
    common::wait_until("a3 enters handler", Duration::from_secs(10), || {
        entered.lock().unwrap().iter().any(|id| id == "a3")
    });
    publish("a4", "key-a");
    common::wait_until(
        "a4 pulled and queued behind active a3",
        Duration::from_secs(10),
        || {
            server
                .reader(CONVERSATIONS_STREAM, "company-conversations-test-computer")
                .is_some_and(|reader| reader.in_flight == 2)
        },
    );
    assert!(
        !entered.lock().unwrap().iter().any(|id| id == "a4"),
        "a4 must stay queued while a3's first attempt is still active"
    );
    gate_a3.notify_one();
    common::wait_until(
        "a4 completes while a3 waits in RetryAfter backoff",
        Duration::from_secs(10),
        || events.lock().unwrap().iter().any(|(_, id, _)| id == "a4"),
    );
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|(_, id, d)| id == "a3" && *d == 2),
        "a3 must not redeliver before its controlled-clock retry delay elapses"
    );
    *clock_now.lock().unwrap() += jiff::SignedDuration::from_secs(121);
    common::wait_until(
        "a3 succeeds on redelivery once controlled clock advances past backoff",
        Duration::from_secs(10),
        || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|(_, id, d)| id == "a3" && *d == 2)
        },
    );
    let log = events.lock().unwrap();
    let pos_a4 = log.iter().position(|(_, id, _)| id == "a4").unwrap();
    let pos_a3_retry = log
        .iter()
        .position(|(_, id, d)| id == "a3" && *d == 2)
        .unwrap();
    assert!(
        pos_a4 < pos_a3_retry,
        "newer ready a4 must proceed ahead of a3's delayed retry: {log:?}"
    );
    drop(log);
    handle.stop_for_handover();

    failed_keyed_dlq_parking_stays_recoverable_and_never_terminates_delivery();
}

fn failed_keyed_dlq_parking_stays_recoverable_and_never_terminates_delivery() {
    use std::collections::HashMap;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use instrukt_core::config::Configuration;
    use instrukt_core::home::Home;
    use instrukt_runner::consumers::{
        KeyedConsumerConfig, KeyedConsumerRuntime, KeyedDelivery, KeyedHandler, KeyedOutcome,
    };
    use instrukt_runner::state::RunnerState;
    use instrukt_runner::transport::{
        ADVISORY_STREAM, CONVERSATIONS_STREAM, CONVERSATIONS_SUBJECT, EventTransport,
    };
    use tokio::sync::{Notify, watch};

    type AttemptGates = HashMap<(String, u64), Arc<Notify>>;

    struct ParkTestHandler {
        seen: Arc<Mutex<Vec<(String, u64, u64)>>>,
        gates: Arc<Mutex<AttemptGates>>,
    }

    impl KeyedHandler for ParkTestHandler {
        fn key(&self, payload: &[u8]) -> Result<String, String> {
            let value: serde_json::Value =
                serde_json::from_slice(payload).map_err(|err| err.to_string())?;
            value["key"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "missing key".to_owned())
        }

        fn handle(
            &self,
            delivery: KeyedDelivery,
            _shutdown: watch::Receiver<bool>,
        ) -> Pin<Box<dyn Future<Output = KeyedOutcome> + Send + '_>> {
            Box::pin(async move {
                let value: serde_json::Value = serde_json::from_slice(&delivery.payload).unwrap();
                let id = value["id"].as_str().unwrap().to_owned();
                let kind = value["kind"].as_str().unwrap().to_owned();
                self.seen
                    .lock()
                    .unwrap()
                    .push((id.clone(), delivery.delivered, delivery.sequence));
                let gate = self
                    .gates
                    .lock()
                    .unwrap()
                    .get(&(id, delivery.delivered))
                    .cloned();
                if let Some(gate) = gate {
                    gate.notified().await;
                }
                if kind == "dead" {
                    KeyedOutcome::DeadLetter {
                        failure: "permanent failure".into(),
                    }
                } else {
                    KeyedOutcome::Ack
                }
            })
        }

        fn on_exhausted(&self, _payload: &[u8], _failure: &str) {}
    }

    let env = common::TestEnv::new();
    let server = NatsServer::new();
    let home = Home::at_user_home(env.home().into());
    std::fs::create_dir_all(home.state_dir()).unwrap();
    let db_path = home.state_dir().join("instrukt.db");
    // Block SQLite open so `park_record`'s dead_lettered event-log write fails.
    std::fs::create_dir_all(&db_path).unwrap();

    let nats_decl = server.declaration(&env, None);
    std::fs::write(
        home.root().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: false}}\n{nats_decl}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let cfg = Configuration::load(&home, None).unwrap();
    let mut config = KeyedConsumerConfig::conversations();
    config.max_deliver = 2;
    config.ack_wait = Duration::from_millis(300);

    let seen = Arc::new(Mutex::new(Vec::new()));
    let gate_attempt_2 = Arc::new(Notify::new());
    let mut gates = HashMap::new();
    gates.insert(("bad-recover".to_owned(), 2), Arc::clone(&gate_attempt_2));
    let handler: Arc<dyn KeyedHandler> = Arc::new(ParkTestHandler {
        seen: Arc::clone(&seen),
        gates: Arc::new(Mutex::new(gates)),
    });

    let transport = Arc::new(EventTransport::from_config(&cfg).unwrap());
    let consumer = KeyedConsumerRuntime::new(
        RunnerState::new(&home),
        transport,
        "test-computer",
        config,
        handler,
    )
    .unwrap();
    consumer.prepare().unwrap();
    let handle = consumer.start(Arc::new(jiff::Timestamp::now)).unwrap();

    let publish = |id: &str, key: &str, kind: &str| {
        let payload = serde_json::json!({ "id": id, "key": key, "kind": kind }).to_string();
        server.publish(CONVERSATIONS_SUBJECT, id, payload.as_bytes());
    };

    // 1. DeadLetter whose park fails on attempt 1 must NOT send AckKind::Term:
    // JetStream redelivers attempt 2 while unrelated keys still succeed.
    publish("bad-recover", "key-bad", "dead");
    publish("good-1", "key-good", "ok");
    common::wait_until(
        "bad-recover redelivered as attempt 2 and unrelated key succeeded",
        Duration::from_secs(10),
        || {
            let log = seen.lock().unwrap();
            log.iter().any(|(id, d, _)| id == "bad-recover" && *d == 2)
                && log.iter().any(|(id, d, _)| id == "good-1" && *d == 1)
        },
    );
    // Restore SQLite before attempt 2 settles so durable parking succeeds.
    std::fs::remove_dir_all(&db_path).unwrap();
    gate_attempt_2.notify_one();
    common::wait_until(
        "bad-recover parked durably and announced in event log",
        Duration::from_secs(10),
        || {
            let dlq = dead_letters(&server, EventScope::Local);
            let db = instrukt_core::state_db::rusqlite::Connection::open(&db_path).ok();
            let announced = db
                .and_then(|conn| {
                    conn.query_row(
                        "SELECT COUNT(*) FROM events WHERE name = 'instrukt.system.event.dead_lettered'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )
                    .ok()
                })
                .unwrap_or(0);
            !dlq.is_empty() && announced >= 1
        },
    );

    // 2. When parking still fails at `max_deliver`, sending Nak(0) emits
    // JetStream's MAX_DELIVERIES advisory (not MSG_TERMINATED) so
    // `park_given_up` retains recovery responsibility.
    let db_backup = home.state_dir().join("instrukt.db.bak");
    std::fs::rename(&db_path, &db_backup).unwrap();
    std::fs::create_dir_all(&db_path).unwrap();
    publish("bad-exhaust", "key-exhaust", "dead");
    common::wait_until(
        "bad-exhaust reached max_deliver without AckKind::Term",
        Duration::from_secs(10),
        || {
            seen.lock()
                .unwrap()
                .iter()
                .any(|(id, d, _)| id == "bad-exhaust" && *d == 2)
        },
    );
    let exhaust_seq = seen
        .lock()
        .unwrap()
        .iter()
        .find(|(id, _, _)| id == "bad-exhaust")
        .map(|(_, _, seq)| *seq)
        .unwrap();
    common::wait_until(
        "MAX_DELIVERIES advisory emitted for unparked exhausted entry",
        Duration::from_secs(10),
        || {
            server
                .messages(ADVISORY_STREAM)
                .into_iter()
                .filter_map(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
                .any(|adv| {
                    adv["type"].as_str() == Some("io.nats.jetstream.advisory.v1.max_deliver")
                        && adv["stream"].as_str() == Some(CONVERSATIONS_STREAM)
                        && adv["stream_seq"].as_u64() == Some(exhaust_seq)
                })
        },
    );
    let terminated_for_exhaust = server
        .messages(ADVISORY_STREAM)
        .into_iter()
        .filter_map(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
        .any(|adv| {
            adv["type"].as_str() == Some("io.nats.jetstream.advisory.v1.terminated")
                && adv["stream"].as_str() == Some(CONVERSATIONS_STREAM)
                && adv["stream_seq"].as_u64() == Some(exhaust_seq)
        });
    assert!(
        !terminated_for_exhaust,
        "failed DLQ park must never emit AckKind::Term"
    );
    handle.stop_for_handover();
}
