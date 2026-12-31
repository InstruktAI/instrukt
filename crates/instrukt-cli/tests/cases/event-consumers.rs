//! Retained reader progress, selection and parking through the real CLI and
//! NATS.
#![allow(clippy::unwrap_used, reason = "test: failed steps fail the test")]

use crate::common;
use crate::fixtures::documented;
use crate::fixtures::event_transport as support;
use common::nats::NatsServer;
use common::nats_proxy::{NatsGate, Rule};
use instrukt_runner::consumers::{MAX_HANDLING_ATTEMPTS, STALE_PENDING};
use instrukt_runner::events::{EventEnvelope, occurrence_id};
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

/// Inspect the parked malformed payload and the CLI's complete failure metadata.
fn inspect_malformed_dead_letters(
    computer: &Computer,
    server: &NatsServer,
    scope: EventScope,
    endpoint_url: &str,
) -> Vec<serde_json::Value> {
    let records = dead_letters(server, scope);
    let source = occurrence_id(&["nats", endpoint_url]);
    let cli_output = computer
        .env
        .run(&computer.env.path(""), ["events", "dead-letters", "--json"])
        .success();
    let mut inspected: Vec<serde_json::Value> =
        serde_json::from_slice(&cli_output.get_output().stdout).unwrap();
    assert_eq!(inspected.len(), records.len());
    inspected.sort_by_key(|record| {
        record["dead_letter_id"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    });
    for (index, record) in records.iter().enumerate() {
        assert_eq!(record["source"], json!(source));
        assert_eq!(record["original_stream"], json!(scope.stream()));
        assert_eq!(record["original_entry_id"], json!("1"));
        assert_eq!(record["attempt_count"], json!(MAX_HANDLING_ATTEMPTS));
        assert_eq!(
            record["original_envelope"]["raw_payload"],
            json!([0, 255, 128])
        );
        let consumer = record["consumer"].as_str().unwrap();
        assert_eq!(
            record["consumer_id"],
            json!(format!("{consumer}-{}", computer.computer()))
        );
        let first: jiff::Timestamp = record["first_attempt_at"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let last: jiff::Timestamp = record["last_attempt_at"].as_str().unwrap().parse().unwrap();
        assert!(first <= last);
        assert_eq!(
            inspected[index],
            json!({
                "consumer": consumer,
                "consumer_id": record["consumer_id"],
                "source": source,
                "original_stream": scope.stream(),
                "original_entry_id": "1",
                "attempt_count": MAX_HANDLING_ATTEMPTS,
                "first_attempt_at": record["first_attempt_at"],
                "last_attempt_at": record["last_attempt_at"],
                "failure": record["failure"].as_str().unwrap(),
                "dead_letter_id": (index + 1).to_string(),
                "transport_source": source,
            })
        );
    }
    records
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
fn repeated_occurrences_are_dropped_until_the_duplicate_window_expires() {
    let computer = Computer::new();
    let mut server = NatsServer::new();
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
    // Exercise the same broker identity after expiry, with a shortened
    // disposable-stream window rather than waiting seven days.
    server.shorten_duplicate_window(EventScope::Local.stream());
    server.stop();
    server.restart();
    common::wait_until(
        "the broker forgets the occurrence ID",
        std::time::Duration::from_secs(5),
        || append(&server, &envelope) == 2,
    );
    computer.tick();
    let reader = computer.reader(&server, EventScope::Local);
    assert_eq!((reader.position, reader.in_flight), (2, 0));
    assert_eq!(computer.accepted(), 1);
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

// Reader recovery regression: the advisory must suffice without a subsequent entry.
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
            parked[0]["original_envelope"]["id"].as_str(),
            computer.accepted()
        ),
        (1, Some("no-outcome"), 0)
    );
}

// The final handling attempt has the decode failure that advisory recovery cannot know.
#[test]
fn normal_parking_preserves_the_malformed_entry_decode_diagnosis() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    server.publish(EventScope::Local.subject(), "malformed", &[0, 255, 128]);
    for _ in 1..MAX_HANDLING_ATTEMPTS {
        computer.tick();
        assert!(dead_letters(&server, EventScope::Local).is_empty());
    }
    computer.tick();
    assert_eq!((computer.accepted(), pending(&server, &computer)), (0, 0));
    let mut records =
        inspect_malformed_dead_letters(&computer, &server, EventScope::Local, &server.url);
    records.sort_by(|a, b| a["consumer"].as_str().cmp(&b["consumer"].as_str()));
    let diagnoses: Vec<_> = records
        .iter()
        .map(|record| {
            json!({
                "consumer": record["consumer"],
                "failure": record["failure"],
            })
        })
        .collect();
    insta::assert_json_snapshot!(diagnoses, @r#"
    [
      {
        "consumer": "agents-reconfigured",
        "failure": "decode: invalid utf-8 sequence of 1 bytes from index 1"
      },
      {
        "consumer": "operator-alert",
        "failure": "decode: invalid utf-8 sequence of 1 bytes from index 1"
      },
      {
        "consumer": "procedure-activation",
        "failure": "decode: invalid utf-8 sequence of 1 bytes from index 1"
      },
      {
        "consumer": "review-delivery",
        "failure": "decode: invalid utf-8 sequence of 1 bytes from index 1"
      }
    ]
    "#);
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC8
#[test]
fn a_failed_park_blocks_later_work_then_parks_and_announces_the_original_failure() {
    let computer = Computer::new();
    let cluster = NatsServer::new();
    let gate = NatsGate::new(&cluster);
    let mut local = NatsServer::new();
    computer.config(&cluster, Some(&local));
    computer.reroute(&cluster.url, &gate.url);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    cluster.publish(EventScope::Cluster.subject(), "malformed", &[0, 255, 128]);
    publish(
        &cluster,
        EventScope::Cluster,
        &event(&computer, "later", "erp.invoice.paid"),
    );
    for _ in 1..MAX_HANDLING_ATTEMPTS {
        computer.tick();
        assert_eq!(computer.accepted(), 0);
    }
    gate.set(Rule::Refuse(
        EventScope::Cluster.dead_letter_subject().into(),
    ));
    computer.tick();
    assert!(dead_letters(&cluster, EventScope::Cluster).is_empty());
    assert_eq!(computer.accepted(), 0);
    assert!(logged(&computer, "instrukt.system.event.dead_lettered").is_empty());

    // Parking can now succeed, but the announcement endpoint is unavailable.
    // All three cluster consumers (`procedure-activation`, `operator-alert`,
    // and `change-notices`) independently park the malformed cluster entry at
    // the next wake, however soon it comes, and only then take up later work.
    // That wake does not stand still until the server would have offered the
    // entry again by itself.
    gate.set(Rule::Pass);
    local.stop();
    let mut wake = crate::fixtures::conversing::Running::spawn(
        computer
            .env
            .instrukt_process(&computer.env.path(""))
            .arg("tick"),
    );
    common::wait_until("the next wake's end", STALE_PENDING / 2, || {
        wake.exited().is_some()
    });
    assert!(wake.exited().unwrap().success());
    assert_eq!(computer.accepted(), 1);
    assert_eq!(computer.reader(&cluster, EventScope::Cluster).in_flight, 0);
    assert_eq!(
        logged(&computer, "instrukt.system.event.dead_lettered"),
        [
            Some("pending".to_owned()),
            Some("pending".to_owned()),
            Some("pending".to_owned()),
        ]
    );
    local.restart();
    computer.tick();
    computer.tick();
    assert_eq!(
        logged(&computer, "instrukt.system.event.dead_lettered"),
        [
            Some("confirmed".to_owned()),
            Some("confirmed".to_owned()),
            Some("confirmed".to_owned()),
        ]
    );
    let records =
        inspect_malformed_dead_letters(&computer, &cluster, EventScope::Cluster, &gate.url);
    assert_eq!(records.len(), 3);
    let activation_record = records
        .iter()
        .find(|record| record["consumer_id"] == json!(computer.group()))
        .unwrap();
    insta::assert_snapshot!(
        activation_record["failure"].as_str().unwrap(),
        @"attempts ran out without an outcome"
    );
    let announcements: Vec<EventEnvelope> = local
        .messages(EventScope::Local.stream())
        .iter()
        .filter_map(|message| serde_json::from_slice::<EventEnvelope>(message).ok())
        .filter(|event| event.event_type == "instrukt.system.event.dead_lettered")
        .collect();
    assert_eq!(announcements.len(), 3);
    let announcement = announcements
        .iter()
        .find(|event| event.data["consumer_id"] == activation_record["consumer_id"])
        .unwrap();
    assert_eq!(
        announcement.data["original_entry_id"],
        activation_record["original_entry_id"]
    );
    assert_eq!(
        announcement.data["original_stream"],
        activation_record["original_stream"]
    );
}

// spec: project/instrukt/spec/feature/runner/event-consumers UC-EC9
#[test]
fn retained_work_catches_up_in_order_and_discarded_work_is_recorded_as_loss() {
    let computer = Computer::new();
    let server = NatsServer::new();
    computer.config(&server, None);
    computer.subscribe("erp.invoice.*");
    computer.tick();
    let lost = append(&server, &event(&computer, "trimmed", "erp.invoice.paid"));
    server.discard(EventScope::Local.stream(), lost);
    append(&server, &event(&computer, "kept", "erp.invoice.paid"));
    assert_eq!(computer.reader(&server, EventScope::Local).unread, 1);
    append(&server, &event(&computer, "new", "erp.invoice.paid"));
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
    assert_eq!((handled, computer.accepted()), (0, 2));
    let accepted: Vec<String> = computer
        .db()
        .prepare("SELECT event_id FROM procedure_activations ORDER BY rowid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(accepted, ["kept", "new"]);
    assert_eq!(pending(&server, &computer), 0);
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

// Activation boundary regression: a wholly unreadable index must fail handling, not settle silently.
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
    assert_eq!(parked.len(), 1);
    assert_eq!(parked[0]["original_envelope"]["id"], json!("paid"));
    assert_eq!(computer.accepted(), 0);
}

// Parking regression: prevent recursive dead-letter announcements.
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
    let parked = dead_letters(&server, EventScope::Local);
    assert_eq!(parked.len(), 1);
    assert_eq!(
        parked[0]["original_envelope"]["id"],
        json!("failed-announcement")
    );
    // Only the received announcement is logged: none is recorded for it.
    assert_eq!(
        logged(&computer, "instrukt.system.event.dead_lettered"),
        [None]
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
        clock: Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>,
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
                        return KeyedOutcome::RetryAfter {
                            delay: Duration::from_secs(120),
                            scheduled_at: (self.clock)(),
                        };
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
            "schema_version: {}\nrunner: {{runtime: t3, disk_headroom_floor: 1}}\nmodules: {{history: false}}\n{nats_decl}",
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
        clock: Arc::clone(&clock),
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
}

#[test]
fn keyed_consumer_controlled_clock_retry_anchors_due_time_to_handler_scheduled_at() {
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
    use instrukt_runner::transport::{CONVERSATIONS_SUBJECT, EventTransport};
    use tokio::sync::watch;

    struct RetryAnchorHandler {
        clock_now: Arc<Mutex<jiff::Timestamp>>,
        deliveries: Arc<Mutex<Vec<u64>>>,
    }

    impl KeyedHandler for RetryAnchorHandler {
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
                self.deliveries.lock().unwrap().push(delivery.delivered);
                if delivery.delivered == 1 {
                    let mut now = self.clock_now.lock().unwrap();
                    let scheduled_at = *now;
                    // Advance the controlled clock before settle_outcome runs,
                    // reproducing an observer advancing INSTRUKT_NOW past T + delay
                    // as soon as the handler commits observable retry state.
                    *now += jiff::SignedDuration::from_mins(10);
                    return KeyedOutcome::RetryAfter {
                        delay: Duration::from_secs(8 * 60),
                        scheduled_at,
                    };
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
            "schema_version: {}\nrunner: {{runtime: t3, disk_headroom_floor: 1}}\nmodules: {{history: false}}\n{nats_decl}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let cfg = Configuration::load(&home, None).unwrap();
    let mut config = KeyedConsumerConfig::conversations();
    config.ack_wait = Duration::from_secs(3);
    config.controlled_clock = true;

    let clock_now = Arc::new(Mutex::new(
        "2030-01-01T10:08:00Z".parse::<jiff::Timestamp>().unwrap(),
    ));
    let clock_reader = Arc::clone(&clock_now);
    let clock: Arc<dyn Fn() -> jiff::Timestamp + Send + Sync> =
        Arc::new(move || *clock_reader.lock().unwrap());

    let deliveries = Arc::new(Mutex::new(Vec::new()));
    let handler: Arc<dyn KeyedHandler> = Arc::new(RetryAnchorHandler {
        clock_now: Arc::clone(&clock_now),
        deliveries: Arc::clone(&deliveries),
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

    let payload = serde_json::json!({ "id": "m1", "key": "key-retry" }).to_string();
    server.publish(CONVERSATIONS_SUBJECT, "m1", payload.as_bytes());

    common::wait_until(
        "attempt 2 dispatched without advancing controlled clock further",
        Duration::from_secs(10),
        || deliveries.lock().unwrap().contains(&2),
    );
    assert_eq!(*deliveries.lock().unwrap(), vec![1, 2]);
    handle.stop_for_handover();
}
