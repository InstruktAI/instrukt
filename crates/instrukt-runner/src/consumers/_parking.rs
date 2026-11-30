//! Dead letters: a message whose attempts ran out is set aside in its
//! endpoint's dead-letter stream, once per reader and message, and announced
//! as a recorded fact the publication round publishes until accepted
//! (`project/instrukt/spec/feature/runner/event-consumers`, Ordered failure
//! and dead letters).

use jiff::Timestamp;
use serde_json::{Value, json};

use super::_reader::{Exhausted, Reader};
use super::ConsumerError;
use crate::events::{DeadLettered, EventRef, ReferenceKind};
use crate::transport::{EventScope, EventTransport, NatsClient, TransportError, nats};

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
        let record = json!({
            "consumer": self.consumer.name, "consumer_id": self.durable(), "source": coordinate.source,
            "original_stream": coordinate.stream, "original_entry_id": coordinate.entry_id,
            "original_envelope": original, "attempt_count": exhausted.attempts,
            "first_attempt_at": exhausted.first_attempt_at, "last_attempt_at": now.to_string(),
            "failure": exhausted.failure,
        });
        // One record per reader and message, however many times it is parked.
        let identity = format!(
            "park:{}:{}:{}",
            coordinate.stream,
            self.durable(),
            exhausted.sequence
        );
        let parked = client
            .publish(
                self.scope.dead_letter_subject(),
                nats::message_id(&identity),
                record.to_string().into_bytes(),
            )
            .map_err(TransportError::from)?;
        if exhausted
            .event
            .is_some_and(|event| event.event_type == DeadLettered::declaration().name)
        {
            tracing::warn!(event = "dead_letter_announcement_parked", consumer = %self.consumer.name, "parking a failed announcement without announcing it again");
            return Ok(());
        }
        let facts = DeadLettered {
            attempt_count: exhausted.attempts.to_string(),
            consumer: self.consumer.name.clone(),
            consumer_id: self.durable(),
            dlq_destination: self.scope.dead_letters().into(),
            failing_stage: exhausted
                .failure
                .split(':')
                .next()
                .unwrap_or("handling")
                .into(),
            original_entry_id: coordinate.entry_id.clone(),
            original_stream: coordinate.stream.clone(),
        };
        let invalid = |error: &dyn std::fmt::Display| {
            crate::state::invalid(&std::path::PathBuf::new(), error.to_string())
        };
        let mut announcement = facts
            .envelope(&self.context(now))
            .map_err(|error| invalid(&error))?;
        // Streams of different servers may use the same sequence.
        announcement.subject = EventRef::new(
            ReferenceKind::StreamEntry,
            &format!(
                "{}/{}/{}",
                coordinate.source, coordinate.stream, coordinate.entry_id
            ),
        )
        .map_err(|error| invalid(&error))?;
        announcement.id = crate::events::occurrence_id(&[
            "instrukt.system.event.dead_lettered",
            &coordinate.source,
            &self.durable(),
            &coordinate.stream,
            &coordinate.entry_id,
        ]);
        announcement.causationid = exhausted.event.map(|event| event.id.clone());
        crate::event_log::record(&self.runtime.state, &announcement, EventScope::Local, now)?;
        tracing::warn!(event = "consumer_entry_parked", consumer = %self.consumer.name, entry_id = %coordinate.entry_id, dead_letter = parked.sequence);
        Ok(())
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
