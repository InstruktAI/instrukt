//! One consumer's reader of one event stream: a durable reader on the
//! stream's server holding one message in flight, offered again until the
//! reaction succeeds or its attempts run out. Network operations never hold
//! the reaction gate or the writer lock.

use std::path::PathBuf;
use std::sync::Mutex;

use async_nats::jetstream::{self, AckKind, consumer, message::StreamMessage};
use instrukt_core::fsx::LockGuard;
use jiff::Timestamp;
use serde_json::Value;

use super::{Consumer, ConsumerError, ConsumerRuntime, MAX_HANDLING_ATTEMPTS, STALE_PENDING};
use crate::events::{EmissionContext, EventEnvelope, EventHomeOwner, EventLost};
use crate::transport::{
    ADVISORY_STREAM, EventScope, GIVE_UP_NOTICES, NatsClient, TransportCoordinate, nats,
};

pub(super) enum DrainState {
    BudgetUsed,
    Waiting,
    /// The stream had nothing more to read: a reader with patience goes
    /// back to waiting on it rather than sleeping.
    Waited,
}

pub(super) struct Reader<'a> {
    pub runtime: &'a ConsumerRuntime,
    pub consumer: &'a Consumer,
    pub scope: EventScope,
    gate: &'a Mutex<()>,
}

/// What an attempt that ran out left to park. The original is unavailable
/// when the stream no longer holds it.
pub(super) struct Exhausted<'m> {
    pub sequence: u64,
    pub payload: Option<&'m [u8]>,
    pub event: Option<&'m EventEnvelope>,
    pub attempts: u64,
    pub first_attempt_at: Option<String>,
    pub failure: String,
}

/// The failure a park records for attempts that ended without an outcome.
const NO_OUTCOME: &str = "attempts ran out without an outcome";

/// The durable reader's name on a stream: one per consumer and computer.
pub(super) fn reader_name(consumer: &str, computer: &str) -> String {
    format!("{consumer}-{computer}")
}

impl<'a> Reader<'a> {
    pub fn new(
        runtime: &'a ConsumerRuntime,
        consumer: &'a Consumer,
        gate: &'a Mutex<()>,
        scope: EventScope,
    ) -> Self {
        Self {
            runtime,
            consumer,
            scope,
            gate,
        }
    }

    /// The durable reader's name on the stream.
    pub fn durable(&self) -> String {
        reader_name(&self.consumer.name, &self.runtime.computer)
    }

    /// The durable reader of this reader's give-up notices on its server.
    fn parker(&self) -> String {
        format!("park-{}", self.durable())
    }

    /// Makes sure the stream, this reader and its parker are on the server.
    pub fn prepare(&self) -> Result<NatsClient, ConsumerError> {
        let client = self.runtime.transport.prepare(self.scope)?;
        client
            .ensure_consumer(
                self.scope.stream(),
                consumer::pull::Config {
                    durable_name: Some(self.durable()),
                    deliver_policy: consumer::DeliverPolicy::New,
                    ack_policy: consumer::AckPolicy::Explicit,
                    ack_wait: STALE_PENDING,
                    max_deliver: i64::from(MAX_HANDLING_ATTEMPTS),
                    max_ack_pending: 1,
                    ..Default::default()
                },
            )
            .map_err(crate::transport::TransportError::from)?;
        client
            .ensure_consumer(
                ADVISORY_STREAM,
                consumer::pull::Config {
                    durable_name: Some(self.parker()),
                    filter_subject: format!("{GIVE_UP_NOTICES}.*.{}", self.durable()),
                    ack_policy: consumer::AckPolicy::Explicit,
                    ..Default::default()
                },
            )
            .map_err(crate::transport::TransportError::from)?;
        Ok(client)
    }

    /// One process at a time reads this stream for this consumer; another
    /// finds the reader busy and leaves it for its next opportunity.
    fn lease(&self) -> Result<Option<LockGuard>, ConsumerError> {
        let path: PathBuf = self
            .runtime
            .state
            .home()
            .state_dir()
            .join("consumer-locks")
            .join(crate::events::occurrence_id(&[
                &self.consumer.name,
                self.scope.stream(),
                &self.runtime.transport.source(self.scope),
            ]));
        Ok(LockGuard::try_acquire(&path).map_err(crate::state::StateError::from)?)
    }

    /// Handles up to `budget` messages; with `patience`, the first read
    /// waits that long for a message to arrive.
    pub fn drain(
        &self,
        now: Timestamp,
        budget: usize,
        patience: Option<std::time::Duration>,
    ) -> Result<DrainState, ConsumerError> {
        let Some(_lease) = self.lease()? else {
            return Ok(DrainState::Waiting);
        };
        let client = self.prepare()?;
        self.record_loss(&client, now)?;
        let mut state = DrainState::BudgetUsed;
        for read in 0..budget {
            let wait = patience.filter(|_| read == 0);
            let Some(message) = client
                .fetch(self.scope.stream(), &self.durable(), 1, wait)
                .map_err(crate::transport::TransportError::from)?
                .pop()
            else {
                state = if patience.is_some() {
                    DrainState::Waited
                } else {
                    DrainState::Waiting
                };
                break;
            };
            if !self.process(&client, &message, now)? {
                state = DrainState::Waiting;
                break;
            }
        }
        // A pull that reached the reader after an attempt's last wait has
        // made the server give its notice; a message no later one followed
        // is parked from it now.
        self.park_given_up(&client, now)?;
        Ok(state)
    }

    /// Records a loss when the stream discarded messages this reader had
    /// not reached: its acknowledged position lags the stream's first.
    fn record_loss(&self, client: &NatsClient, now: Timestamp) -> Result<(), ConsumerError> {
        let transport =
            |error| ConsumerError::Transport(crate::transport::TransportError::from(error));
        let Some(reader) = client
            .consumer_info(self.scope.stream(), &self.durable())
            .map_err(transport)?
        else {
            return Ok(());
        };
        let Some(stream) = client.stream_info(self.scope.stream()).map_err(transport)? else {
            return Ok(());
        };
        let floor = reader.ack_floor.stream_sequence;
        let first = stream.state.first_sequence;
        if first <= floor + 1 {
            return Ok(());
        }
        let source = self.runtime.transport.source(self.scope);
        let lost = EventLost {
            consumer: self.consumer.name.clone(),
            stream: self.scope.stream().into(),
            first_lost: (floor + 1).to_string(),
            last_lost: (first - 1).to_string(),
        };
        tracing::warn!(event = "consumer_messages_lost", consumer = %self.consumer.name, stream = self.scope.stream(), first_lost = floor + 1, last_lost = first - 1);
        let envelope = lost
            .envelope(&source, &self.context(now))
            .map_err(|error| crate::state::invalid(&std::path::PathBuf::new(), error))?;
        crate::event_log::record(&self.runtime.state, &envelope, EventScope::Local, now)?;
        Ok(())
    }

    pub fn context(&self, now: Timestamp) -> EmissionContext {
        EmissionContext {
            source: self.runtime.computer.clone(),
            time: now,
            project_owner: EventHomeOwner::None,
            caller_session: None,
        }
    }

    pub fn coordinate(&self, sequence: u64) -> TransportCoordinate {
        TransportCoordinate {
            source: self.runtime.transport.source(self.scope),
            stream: self.scope.stream().into(),
            entry_id: sequence.to_string(),
        }
    }

    /// Handles one message. Returns whether later messages may follow now.
    fn process(
        &self,
        client: &NatsClient,
        message: &jetstream::Message,
        now: Timestamp,
    ) -> Result<bool, ConsumerError> {
        let info = message
            .info()
            .map_err(|error| ConsumerError::Transport(nats_failure("message", &error)))?;
        let (sequence, delivered, published) = (
            info.stream_sequence,
            u64::try_from(info.delivered).unwrap_or(u64::MAX),
            info.published,
        );
        // A message whose attempts ran out without being parked lies between
        // the position and this one: it is parked before later work.
        self.park_skipped(client, sequence, now)?;
        let coordinate = self.coordinate(sequence);
        let decoded = std::str::from_utf8(&message.payload)
            .map_err(|error| error.to_string())
            .and_then(|value| EventEnvelope::decode(value).map_err(|error| error.to_string()));
        if let Ok(event) = &decoded {
            crate::event_log::materialize(&self.runtime.state, event, &coordinate, now)?;
        }
        // The reacting computer is read as each external fact is read, so a
        // fact read after a change is handled under the new setting.
        let reacting = match &decoded {
            Ok(event)
                if self.consumer.interest.external_on_reacting && super::is_external(event) =>
            {
                instrukt_core::config::Configuration::load_global(self.runtime.state.home())?
                    .reacting_computer()
                    .map(|computer| computer.to_string())
            }
            _ => None,
        };
        let gate = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = match &decoded {
            Ok(event)
                if !self.consumer.interest.matches(
                    event,
                    &self.runtime.computer,
                    reacting.as_deref(),
                ) =>
            {
                Ok(Value::from("uninterested"))
            }
            Ok(event) => {
                caught(|| (self.consumer.reaction)(event, now).map_err(|error| error.to_string()))
            }
            Err(error) => Err(format!("decode: {error}")),
        };
        drop(gate);
        let failure = match result {
            Ok(outcome) => {
                settle(message, AckKind::Ack)?;
                tracing::debug!(event = "consumer_entry_settled", consumer = %self.consumer.name, stream = self.scope.stream(), entry_id = %coordinate.entry_id, %outcome);
                return Ok(true);
            }
            Err(failure) => failure,
        };
        if delivered < u64::from(MAX_HANDLING_ATTEMPTS) {
            tracing::warn!(event = "consumer_attempt_failed", consumer = %self.consumer.name, entry_id = %coordinate.entry_id, attempts = delivered, failure = %failure);
            settle(message, AckKind::Nak(None))?;
            return Ok(false);
        }
        // Only this attempt knows its failure: it parks the message itself.
        if let Err(unparked) = self.park(
            client,
            &Exhausted {
                sequence,
                payload: Some(&message.payload),
                event: decoded.as_ref().ok(),
                attempts: delivered,
                first_attempt_at: stream_time(published.unix_timestamp_nanos()),
                failure,
            },
            now,
        ) {
            // Handed back, the message has no attempt left: the server gives
            // up on it at the next read, which parks it before any later one.
            // Unsettled, it would hold back every later one, and the wake that
            // asks for them, until STALE_PENDING has passed.
            if let Err(error) = settle(message, AckKind::Nak(None)) {
                tracing::warn!(event = "consumer_unparked_entry_kept", consumer = %self.consumer.name, entry_id = %coordinate.entry_id, %error);
            }
            return Err(unparked);
        }
        settle(message, AckKind::Term)?;
        Ok(true)
    }

    /// Parks each message the stream still holds between this reader's
    /// acknowledged position and `sequence`, the message it was just
    /// handed: with one message in flight, such a message is one whose
    /// attempts ran out unparked. A message the stream no longer holds there
    /// was discarded before the reader reached it: a loss, recorded as one.
    fn park_skipped(
        &self,
        client: &NatsClient,
        sequence: u64,
        now: Timestamp,
    ) -> Result<(), ConsumerError> {
        let Some(reader) = client
            .consumer_info(self.scope.stream(), &self.durable())
            .map_err(crate::transport::TransportError::from)?
        else {
            return Ok(());
        };
        for skipped in reader.ack_floor.stream_sequence + 1..sequence {
            let Some(original) = client
                .message(self.scope.stream(), skipped)
                .map_err(crate::transport::TransportError::from)?
            else {
                continue;
            };
            self.park_original(
                client,
                skipped,
                Some(&original),
                u64::from(MAX_HANDLING_ATTEMPTS),
                now,
            )?;
        }
        Ok(())
    }

    /// Parks each message whose attempts ran out without an outcome, from
    /// the server's notices, also when no later message follows it.
    fn park_given_up(&self, client: &NatsClient, now: Timestamp) -> Result<(), ConsumerError> {
        let notices = client
            .fetch(
                ADVISORY_STREAM,
                &self.parker(),
                super::TICK_ENTRY_BUDGET,
                None,
            )
            .map_err(crate::transport::TransportError::from)?;
        for notice in notices {
            let facts: Value = serde_json::from_slice(&notice.payload).unwrap_or(Value::Null);
            let (Some(stream), Some(sequence)) = (
                facts["stream"].as_str().and_then(EventScope::of_stream),
                facts["stream_seq"].as_u64(),
            ) else {
                tracing::warn!(event = "give_up_notice_unreadable", consumer = %self.consumer.name, notice = %String::from_utf8_lossy(&notice.payload));
                settle(&notice, AckKind::Ack)?;
                continue;
            };
            Reader::new(self.runtime, self.consumer, self.gate, stream).park_unsettled(
                client,
                sequence,
                facts["deliveries"].as_u64().unwrap_or(0),
                now,
            )?;
            settle(&notice, AckKind::Ack)?;
        }
        Ok(())
    }

    /// Parks the message at `sequence`, whose `attempts` ended without an
    /// outcome; a message the stream no longer holds is parked unavailable.
    fn park_unsettled(
        &self,
        client: &NatsClient,
        sequence: u64,
        attempts: u64,
        now: Timestamp,
    ) -> Result<(), ConsumerError> {
        let original = client
            .message(self.scope.stream(), sequence)
            .map_err(crate::transport::TransportError::from)?;
        self.park_original(client, sequence, original.as_ref(), attempts, now)
    }

    /// Parks the message at `sequence`, `original` as the stream holds it,
    /// whose `attempts` ended without an outcome.
    fn park_original(
        &self,
        client: &NatsClient,
        sequence: u64,
        original: Option<&StreamMessage>,
        attempts: u64,
        now: Timestamp,
    ) -> Result<(), ConsumerError> {
        let decoded = original.and_then(|message| {
            std::str::from_utf8(&message.payload)
                .ok()
                .and_then(|value| EventEnvelope::decode(value).ok())
        });
        self.park(
            client,
            &Exhausted {
                sequence,
                payload: original.map(|message| &message.payload[..]),
                event: decoded.as_ref(),
                attempts,
                first_attempt_at: original
                    .and_then(|message| stream_time(message.time.unix_timestamp_nanos())),
                failure: NO_OUTCOME.into(),
            },
            now,
        )
    }

    /// This reader as its already-inspected endpoint shows it, for status,
    /// with each provisioned durable reader (`parker` or stream reader) its
    /// endpoint lacks. Shared per-scope stream checks live in
    /// [`super::inspect`], so scopes shared by multiple consumers are checked
    /// once.
    pub fn inspect_on(
        &self,
        client: &NatsClient,
        dead_letters: Option<u64>,
    ) -> Result<(Value, Vec<String>), ConsumerError> {
        let transport =
            |error| ConsumerError::Transport(crate::transport::TransportError::from(error));
        let mut missing = Vec::new();
        let parker = client
            .consumer_info(ADVISORY_STREAM, &self.parker())
            .map_err(transport)?;
        if parker.is_none() {
            missing.push(format!("the reader {}", self.parker()));
        }
        let reader = client
            .consumer_info(self.scope.stream(), &self.durable())
            .map_err(transport)?;
        let mut reading = serde_json::json!({
            "consumer": self.consumer.name,
            "scope": self.scope.as_str(),
            "reachable": true,
            "stream": self.scope.stream(),
            "reader": null,
            "dead_letters": dead_letters,
        });
        match reader {
            Some(reader) => {
                reading["reader"] = self.durable().into();
                reading["position"] = reader.ack_floor.stream_sequence.into();
                reading["pending"] = reader.num_ack_pending.into();
                reading["lag"] = reader.num_pending.into();
            }
            None => missing.push(format!("the reader {}", self.durable())),
        }
        Ok((reading, missing))
    }
}

/// A stream time, given in nanoseconds since the epoch, as instrukt writes
/// times.
fn stream_time(nanoseconds: i128) -> Option<String> {
    Timestamp::from_nanosecond(nanoseconds)
        .ok()
        .map(|time| time.to_string())
}

fn nats_failure(
    what: &'static str,
    error: &dyn std::fmt::Display,
) -> crate::transport::TransportError {
    crate::transport::TransportError::Nats(crate::transport::NatsError::Failed {
        what,
        detail: error.to_string(),
    })
}

fn settle(message: &jetstream::Message, kind: AckKind) -> Result<(), ConsumerError> {
    nats::acknowledge(message, kind).map_err(|error| ConsumerError::Transport(error.into()))
}

/// Calls a reaction, turning a panic into a failed attempt: the message
/// counts it as any failure, and the reader thread goes on.
fn caught<T>(reaction: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(reaction)).unwrap_or_else(|panic| {
        let cause = panic
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no message".to_owned());
        Err(format!("the reaction panicked: {cause}"))
    })
}

#[cfg(test)]
mod reaction_tests {
    use super::caught;

    #[test]
    fn a_panicking_reaction_is_a_failed_attempt() {
        // A panic is a failed attempt with a cause, as a returned failure is.
        let failed = caught::<()>(|| panic!("broken reaction"));
        assert!(failed.is_err_and(|cause| !cause.is_empty()));
        assert_eq!(caught(|| Ok::<_, String>(7)), Ok(7));
    }
}
