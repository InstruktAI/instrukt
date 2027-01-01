//! Scoped event publication over the two messaging endpoints. A source
//! identity names a server, never a credential.

pub mod _conversation_relay;
pub mod nats;
pub mod peers;

pub use _conversation_relay as conversation_relay;

use async_nats::jetstream::stream;
use instrukt_core::config::Configuration;
use serde::{Deserialize, Serialize};

use crate::event_log::DbEventLog;
use crate::events::{EnvelopeError, EventEnvelope};

pub use nats::{NatsClient, NatsEndpoints, NatsError};

/// The most messages an event stream keeps; the oldest are discarded.
pub const STREAM_MAXLEN: i64 = 10_000;

/// How long a stream drops a repeat of a message identity.
pub const DUPLICATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// What a message carries beside its identity and its event, which the server
/// counts too.
const IDENTITY_FRAMING: &str = "NATS/1.0\r\nNats-Msg-Id: \r\n\r\n";

/// The stream on each server keeping the server's notices that a reader's
/// attempts at a message ran out.
pub const ADVISORY_STREAM: &str = "INSTRUKT_ADVISORIES";

/// The subjects of those notices; a reader's own end in `.<stream>.<reader>`.
pub const GIVE_UP_NOTICES: &str = "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES";

/// The local JetStream stream holding inbound company conversation messages,
/// structurally isolated from `INSTRUKT_LOCAL` and `INSTRUKT_EVENTS`.
pub const CONVERSATIONS_STREAM: &str = "INSTRUKT_CONVERSATIONS";

/// The single subject company connectors publish inbound messages to.
pub const CONVERSATIONS_SUBJECT: &str = "instrukt.local.conversations";

/// The logical consumer name for the runner's keyed company conversation worker.
pub const CONVERSATIONS_CONSUMER: &str = "company-conversations";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventScope {
    Local,
    Cluster,
}

impl EventScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Cluster => "cluster",
        }
    }

    /// The scope's event stream on its endpoint.
    pub fn stream(self) -> &'static str {
        match self {
            Self::Local => "INSTRUKT_LOCAL",
            Self::Cluster => "INSTRUKT_EVENTS",
        }
    }

    /// The subject events of this scope are published to.
    pub fn subject(self) -> &'static str {
        match self {
            Self::Local => "instrukt.local.events",
            Self::Cluster => "instrukt.cluster.events",
        }
    }

    /// The scope's dead-letter stream on its endpoint.
    pub fn dead_letters(self) -> &'static str {
        match self {
            Self::Local => "INSTRUKT_LOCAL_DLQ",
            Self::Cluster => "INSTRUKT_DLQ",
        }
    }

    /// The subject of the scope's dead-letter stream.
    pub fn dead_letter_subject(self) -> &'static str {
        match self {
            Self::Local => "instrukt.local.dlq",
            Self::Cluster => "instrukt.cluster.dlq",
        }
    }

    /// The scope whose domain event stream `stream` is. Never matches
    /// `INSTRUKT_CONVERSATIONS`, preserving wildcard procedure-activation
    /// isolation (`UC-CV5`).
    pub fn of_stream(stream: &str) -> Option<Self> {
        [Self::Local, Self::Cluster]
            .into_iter()
            .find(|scope| scope.stream() == stream)
    }

    /// The scope whose dead-letter stream and advisory parker own `stream`:
    /// includes `INSTRUKT_CONVERSATIONS` on `EventScope::Local`.
    pub fn dlq_scope_of_stream(stream: &str) -> Option<Self> {
        Self::of_stream(stream).or_else(|| (stream == CONVERSATIONS_STREAM).then_some(Self::Local))
    }
}

/// Retired platform vocabulary stays local. Relayed producers explicitly use cluster.
pub fn scope_of(event_type: &str) -> EventScope {
    match event_type.split('.').next() {
        Some("instrukt" | "runner" | "workflow") => EventScope::Local,
        _ => EventScope::Cluster,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportCoordinate {
    pub source: String,
    pub stream: String,
    pub entry_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error(transparent)]
    Config(#[from] instrukt_core::config::ConfigError),
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
    #[error(transparent)]
    Log(#[from] crate::events::EventLogError),
    #[error(transparent)]
    State(#[from] crate::state::StateError),
    #[error(transparent)]
    Nats(#[from] NatsError),
}

/// Event publication over the two messaging endpoints: each scope's stream
/// on its endpoint, provisioned by the first use that needs it
/// (`project/instrukt/spec/feature/runner/event-transport`).
pub struct EventTransport {
    endpoints: NatsEndpoints,
}

impl EventTransport {
    /// The endpoints `config` declares under `nats`; nothing is connected yet.
    pub fn from_config(config: &Configuration) -> Result<Self, TransportError> {
        Ok(Self {
            endpoints: NatsEndpoints::new(config.nats()?),
        })
    }

    /// The client of `scope`'s endpoint.
    pub fn endpoint(&self, scope: EventScope) -> Result<NatsClient, TransportError> {
        Ok(self.endpoints.endpoint(scope)?)
    }

    /// The identity of `scope`'s server in transport coordinates.
    pub fn source(&self, scope: EventScope) -> String {
        crate::events::occurrence_id(&["nats", self.endpoints.url(scope)])
    }

    /// Makes sure `scope`'s event, dead-letter and advisory streams are on
    /// its endpoint, and returns its client.
    pub fn prepare(&self, scope: EventScope) -> Result<NatsClient, TransportError> {
        let client = self.endpoint(scope)?;
        client.ensure_stream(stream::Config {
            name: scope.stream().into(),
            subjects: vec![scope.subject().into()],
            max_messages: STREAM_MAXLEN,
            discard: stream::DiscardPolicy::Old,
            duplicate_window: DUPLICATE_WINDOW,
            allow_direct: true,
            ..Default::default()
        })?;
        client.ensure_stream(stream::Config {
            name: scope.dead_letters().into(),
            subjects: vec![scope.dead_letter_subject().into()],
            duplicate_window: DUPLICATE_WINDOW,
            ..Default::default()
        })?;
        client.ensure_stream(stream::Config {
            name: ADVISORY_STREAM.into(),
            subjects: vec![format!("{GIVE_UP_NOTICES}.>")],
            max_age: DUPLICATE_WINDOW,
            ..Default::default()
        })?;
        Ok(client)
    }

    /// Makes sure `INSTRUKT_CONVERSATIONS`, `INSTRUKT_LOCAL_DLQ`, and
    /// `INSTRUKT_ADVISORIES` are provisioned on `EventScope::Local` alone,
    /// without touching `INSTRUKT_LOCAL`, `INSTRUKT_EVENTS`, or the cluster
    /// endpoint.
    pub fn prepare_conversations(&self) -> Result<NatsClient, TransportError> {
        let client = self.endpoint(EventScope::Local)?;
        client.ensure_stream(stream::Config {
            name: CONVERSATIONS_STREAM.into(),
            subjects: vec![CONVERSATIONS_SUBJECT.into()],
            max_messages: STREAM_MAXLEN,
            discard: stream::DiscardPolicy::Old,
            duplicate_window: DUPLICATE_WINDOW,
            allow_direct: true,
            ..Default::default()
        })?;
        client.ensure_stream(stream::Config {
            name: EventScope::Local.dead_letters().into(),
            subjects: vec![EventScope::Local.dead_letter_subject().into()],
            duplicate_window: DUPLICATE_WINDOW,
            ..Default::default()
        })?;
        client.ensure_stream(stream::Config {
            name: ADVISORY_STREAM.into(),
            subjects: vec![format!("{GIVE_UP_NOTICES}.>")],
            max_age: DUPLICATE_WINDOW,
            ..Default::default()
        })?;
        Ok(client)
    }

    /// Publishes an inbound company conversation payload to
    /// `INSTRUKT_CONVERSATIONS` on `EventScope::Local` with deterministic
    /// `Nats-Msg-Id` deduplication. Never writes to `INSTRUKT_LOCAL`,
    /// `INSTRUKT_EVENTS`, or SQLite `events`.
    pub fn publish_conversation(
        &self,
        msg_id: &str,
        payload: Vec<u8>,
    ) -> Result<TransportCoordinate, TransportError> {
        let accepted = verify_conversations_pub_ack(self.endpoint(EventScope::Local)?.publish(
            CONVERSATIONS_SUBJECT,
            nats::message_id(msg_id),
            payload,
        )?)?;
        Ok(TransportCoordinate {
            source: self.source(EventScope::Local),
            stream: accepted.stream,
            entry_id: accepted.sequence.to_string(),
        })
    }

    /// Publishes `event` to `scope`'s stream under its occurrence ID; a
    /// repeat names the message the stream already holds. Relay boundaries
    /// pass Cluster regardless of the producer's vocabulary.
    pub fn publish(
        &self,
        scope: EventScope,
        event: &EventEnvelope,
    ) -> Result<TransportCoordinate, TransportError> {
        self.append(scope, &event.id, event)
    }

    /// Publishes an external fact under its claim: the stream stores one
    /// message per claim and drops a repeat. A publication whose answer was
    /// lost may have been stored: the next attempt is then dropped as a repeat
    /// and answered as accepted, so it never stores a second message. `None`
    /// when the event is larger than the server accepts in one message, which
    /// no later attempt changes. The cluster stream has to be prepared.
    pub fn publish_claimed(
        &self,
        event: &EventEnvelope,
        claim: &str,
    ) -> Result<Option<TransportCoordinate>, TransportError> {
        let identity = format!("claim:{}", crate::events::occurrence_id(&[claim]));
        let accepts = self.endpoint(EventScope::Cluster)?.max_payload();
        if event.encode()?.len() + identity.len() + IDENTITY_FRAMING.len() > accepts {
            return Ok(None);
        }
        self.append(EventScope::Cluster, &identity, event).map(Some)
    }

    fn append(
        &self,
        scope: EventScope,
        identity: &str,
        event: &EventEnvelope,
    ) -> Result<TransportCoordinate, TransportError> {
        let accepted = self.endpoint(scope)?.publish(
            scope.subject(),
            nats::message_id(identity),
            event.encode()?.into_bytes(),
        )?;
        Ok(TransportCoordinate {
            source: self.source(scope),
            stream: accepted.stream,
            entry_id: accepted.sequence.to_string(),
        })
    }

    /// Publishes the oldest pending local facts again under their
    /// occurrence IDs, a bounded batch per scope. Each scope proceeds
    /// independently; a failing endpoint gets one opportunity per round. No
    /// network operation is inside a local write section.
    pub fn publish_pending(&self, log: &DbEventLog) -> Result<(), TransportError> {
        self.publish_pending_for(log, &[EventScope::Local, EventScope::Cluster])
    }

    /// Publishes the oldest pending facts for the selected `scopes`, each in
    /// its own independent thread.
    pub fn publish_pending_for(
        &self,
        log: &DbEventLog,
        scopes: &[EventScope],
    ) -> Result<(), TransportError> {
        let pending = log.unconfirmed()?;
        std::thread::scope(|threads| {
            for &scope in scopes {
                let pending = &pending;
                threads.spawn(move || {
                    for publication in pending.iter().filter(|entry| entry.scope == scope) {
                        match self.publish(scope, &publication.envelope) {
                            Ok(coordinate) => {
                                if let Err(error) = log.confirm(&publication.envelope.id, &coordinate) {
                                    tracing::warn!(event = "event_publication_unconfirmed", error = %error);
                                }
                            }
                            Err(error) => {
                                if let Err(record_error) = log.publication_failed(&publication.envelope.id, &error.to_string()) {
                                    tracing::warn!(event = "event_publication_failure_not_recorded", error = %record_error);
                                }
                                tracing::warn!(event = "event_publication_pending", id = %publication.envelope.id, error = %error);
                                break;
                            }
                        }
                    }
                });
            }
        });
        Ok(())
    }
}

/// Verify that a JetStream publish acknowledgement for an inbound conversation
/// message landed on `INSTRUKT_CONVERSATIONS` (including recognized duplicates).
pub(crate) fn verify_conversations_pub_ack(
    ack: async_nats::jetstream::publish::PublishAck,
) -> Result<async_nats::jetstream::publish::PublishAck, NatsError> {
    if ack.stream != CONVERSATIONS_STREAM {
        return Err(NatsError::Failed {
            what: "publish",
            detail: format!(
                "unexpected JetStream PubAck stream `{}` (expected `{CONVERSATIONS_STREAM}`)",
                ack.stream
            ),
        });
    }
    Ok(ack)
}

/// Announces at once what a command just recorded: publishes this
/// computer's unconfirmed facts the way the runner's round does, while the
/// admitted configuration enables events anywhere. What does not get out
/// stays pending for the round (`project/instrukt/spec/feature/runner/event-transport`).
pub fn announce(home: &instrukt_core::home::Home, now: jiff::Timestamp) {
    let announced = (|| -> Result<(), Box<dyn std::error::Error>> {
        let admitted = instrukt_core::config::Admitted::load(home)?.generation;
        if !admitted.events_admitted() {
            return Ok(());
        }
        let log = DbEventLog::new(crate::state::RunnerState::new(home), now);
        EventTransport::from_config(admitted.global())?.publish_pending(&log)?;
        Ok(())
    })();
    if let Err(error) = announced {
        tracing::warn!(
            event = "event_announcement_pending",
            %error,
            "the recorded facts stay pending for the runner's round"
        );
    }
}
