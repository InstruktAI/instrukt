//! Dead letters: a message whose attempts ran out is set aside in its
//! endpoint's dead-letter stream, once per reader and message, and announced
//! as a recorded fact the publication round publishes until accepted
//! (`project/instrukt/spec/feature/runner/event-consumers`, Ordered failure
//! and dead letters).

use jiff::Timestamp;
use serde_json::{Value, json};

use super::_reader::{Exhausted, Reader};
use super::ConsumerError;
use crate::events::{DeadLettered, EmissionContext, EventHomeOwner, EventRef, ReferenceKind};
use crate::state::RunnerState;
use crate::transport::{
    EventScope, EventTransport, NatsClient, TransportCoordinate, TransportError, nats,
};

/// Parameters for parking one exhausted message onto its endpoint's DLQ stream
/// and recording the sanitized `instrukt.system.event.dead_lettered` announcement.
pub(super) struct ParkEntry<'a> {
    pub state: &'a RunnerState,
    pub computer: &'a str,
    pub consumer: &'a str,
    pub durable: &'a str,
    pub scope: EventScope,
    pub coordinate: TransportCoordinate,
    pub original: Value,
    pub attempts: u64,
    pub first_attempt_at: Option<String>,
    pub failure: &'a str,
    pub causation_id: Option<String>,
    pub is_dead_letter_announcement: bool,
}

/// Shared dead-letter parking for both serialized and keyed consumers.
/// Retains the original payload inside the host-local DLQ stream while
/// emitting only coordinates, consumer identity, attempt count, and failure
/// stage in `instrukt.system.event.dead_lettered` (never conversation text or
/// credentials).
pub(super) fn park_record(
    client: &NatsClient,
    entry: ParkEntry<'_>,
    now: Timestamp,
) -> Result<(), ConsumerError> {
    let record = json!({
        "consumer": entry.consumer,
        "consumer_id": entry.durable,
        "source": entry.coordinate.source,
        "original_stream": entry.coordinate.stream,
        "original_entry_id": entry.coordinate.entry_id,
        "original_envelope": entry.original,
        "attempt_count": entry.attempts,
        "first_attempt_at": entry.first_attempt_at,
        "last_attempt_at": now.to_string(),
        "failure": entry.failure,
    });
    // One record per reader and message, however many times it is parked.
    let identity = format!(
        "park:{}:{}:{}",
        entry.coordinate.stream, entry.durable, entry.coordinate.entry_id
    );
    let parked = client
        .publish(
            entry.scope.dead_letter_subject(),
            nats::message_id(&identity),
            record.to_string().into_bytes(),
        )
        .map_err(TransportError::from)?;
    if entry.is_dead_letter_announcement {
        tracing::warn!(
            event = "dead_letter_announcement_parked",
            consumer = %entry.consumer,
            "parking a failed announcement without announcing it again"
        );
        return Ok(());
    }
    let facts = DeadLettered {
        attempt_count: entry.attempts.to_string(),
        consumer: entry.consumer.to_owned(),
        consumer_id: entry.durable.to_owned(),
        dlq_destination: entry.scope.dead_letters().into(),
        failing_stage: entry.failure.split(':').next().unwrap_or("handling").into(),
        original_entry_id: entry.coordinate.entry_id.clone(),
        original_stream: entry.coordinate.stream.clone(),
    };
    let invalid = |error: &dyn std::fmt::Display| {
        crate::state::invalid(&std::path::PathBuf::new(), error.to_string())
    };
    let context = EmissionContext {
        source: entry.computer.to_owned(),
        time: now,
        project_owner: EventHomeOwner::None,
        caller_session: None,
    };
    let mut announcement = facts.envelope(&context).map_err(|error| invalid(&error))?;
    // Streams of different servers may use the same sequence.
    announcement.subject = EventRef::new(
        ReferenceKind::StreamEntry,
        &format!(
            "{}/{}/{}",
            entry.coordinate.source, entry.coordinate.stream, entry.coordinate.entry_id
        ),
    )
    .map_err(|error| invalid(&error))?;
    announcement.id = crate::events::occurrence_id(&[
        "instrukt.system.event.dead_lettered",
        &entry.coordinate.source,
        entry.durable,
        &entry.coordinate.stream,
        &entry.coordinate.entry_id,
    ]);
    announcement.causationid = entry.causation_id;
    crate::event_log::record(entry.state, &announcement, EventScope::Local, now)?;
    tracing::warn!(
        event = "consumer_entry_parked",
        consumer = %entry.consumer,
        entry_id = %entry.coordinate.entry_id,
        dead_letter = parked.sequence
    );
    Ok(())
}

impl Reader<'_> {
    pub fn park(
        &self,
        client: &NatsClient,
        exhausted: &Exhausted<'_>,
        now: Timestamp,
    ) -> Result<(), ConsumerError> {
        let coordinate = self.coordinate(exhausted.sequence);
        // A message the stream no longer holds is recorded unavailable.
        let original = match (exhausted.event, exhausted.payload) {
            (Some(event), _) => serde_json::to_value(event)
                .map_err(|error| crate::state::invalid(&std::path::PathBuf::new(), error))?,
            (None, Some(payload)) => json!({"raw_payload": payload}),
            (None, None) => Value::Null,
        };
        let durable = self.durable();
        park_record(
            client,
            ParkEntry {
                state: &self.runtime.state,
                computer: &self.runtime.computer,
                consumer: &self.consumer.name,
                durable: &durable,
                scope: self.scope,
                coordinate,
                original,
                attempts: exhausted.attempts,
                first_attempt_at: exhausted.first_attempt_at.clone(),
                failure: &exhausted.failure,
                causation_id: exhausted.event.map(|event| event.id.clone()),
                is_dead_letter_announcement: exhausted
                    .event
                    .is_some_and(|event| event.event_type == DeadLettered::declaration().name),
            },
            now,
        )
    }
}

/// Every record in `scope`'s dead-letter stream, oldest first, with its
/// dead-letter identity and its server.
pub(super) fn read(transport: &EventTransport, scope: EventScope) -> anyhow::Result<Vec<Value>> {
    let client = transport.endpoint(scope)?;
    let Some(info) = client.stream_info(scope.dead_letters())? else {
        return Ok(Vec::new());
    };
    let mut letters = Vec::new();
    if info.state.messages == 0 {
        return Ok(letters);
    }
    for sequence in info.state.first_sequence..=info.state.last_sequence {
        let Some(message) = client.message(scope.dead_letters(), sequence)? else {
            continue;
        };
        let record: Value = serde_json::from_slice(&message.payload).map_err(|error| {
            anyhow::anyhow!("invalid retained dead-letter record at {sequence}: {error}")
        })?;
        let mut facts = serde_json::Map::new();
        for field in [
            "consumer",
            "consumer_id",
            "source",
            "original_stream",
            "original_entry_id",
            "attempt_count",
            "first_attempt_at",
            "last_attempt_at",
            "failure",
        ] {
            if let Some(value) = record.get(field) {
                facts.insert(field.into(), value.clone());
            }
        }
        facts.insert("dead_letter_id".into(), sequence.to_string().into());
        facts.insert("transport_source".into(), transport.source(scope).into());
        letters.push(Value::Object(facts));
    }
    Ok(letters)
}
