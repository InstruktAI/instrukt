//! Scoped event publication over the two messaging endpoints, and the Redis
//! connections the fleet query, history and sign-in returns use. A source
//! identity names a server or endpoint/database, never a credential.

mod _endpoint;
mod _reachability;
pub mod nats;

use std::sync::Arc;

use async_nats::jetstream::stream;
use instrukt_core::config::Configuration;
use serde::{Deserialize, Serialize};

use crate::event_log::DbEventLog;
use crate::events::{EnvelopeError, EventEnvelope};
use crate::state::RunnerState;

pub(crate) use _endpoint::Endpoint;
pub(crate) use _reachability::retire_unconfigured as retire_unconfigured_reachability;
pub use nats::{NatsClient, NatsEndpoints, NatsError};

/// Logical source identities for the currently configured Redis endpoints,
/// derived from endpoint URLs alone (no credential resolution). Returns
/// `Err(_)` on configuration or URL errors so retirement callers never prune
/// active endpoints on a transient configuration failure.
pub(crate) fn configured_source_identities(
    config: &Configuration,
) -> Result<Vec<String>, TransportError> {
    let mut sources = Vec::new();
    for (scope, url) in [
        ("cluster", config.cluster_redis_url()?),
        ("local", config.local_redis_url()?),
    ] {
        if let Some(url) = url {
            let identity = _endpoint::endpoint_identity_from_url(&url, scope)?;
            if !sources.contains(&identity) {
                sources.push(identity);
            }
        }
    }
    Ok(sources)
}

/// The most messages an event stream keeps; the oldest are discarded.
pub const STREAM_MAXLEN: i64 = 10_000;

/// How long a stream drops a repeat of a message identity.
pub const DUPLICATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);

/// The stream on each server keeping the server's notices that a reader's
/// attempts at a message ran out.
pub const ADVISORY_STREAM: &str = "INSTRUKT_ADVISORIES";

/// The subjects of those notices; a reader's own end in `.<stream>.<reader>`.
pub const GIVE_UP_NOTICES: &str = "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES";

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

    /// The scope whose event stream `stream` is.
    pub fn of_stream(stream: &str) -> Option<Self> {
        [Self::Local, Self::Cluster]
            .into_iter()
            .find(|scope| scope.stream() == stream)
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
    #[error(
        "invalid redis.{scope}.url; configure a supported Redis endpoint without inline credentials"
    )]
    Url { scope: &'static str },
    #[error("Redis source {source_id} failed ({kind})")]
    Redis {
        source_id: String,
        kind: String,
        class: RedisFailure,
    },
}

/// Which side a Redis failure came from: the store could not be reached or
/// its connection failed, or the store answered with an error (or with an
/// answer that could not be used).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedisFailure {
    /// A connection or I/O failure: the store was not reached, or stopped
    /// answering.
    Connection,
    /// The store answered, refusing the operation or with an answer that
    /// could not be read.
    Reply,
}

impl TransportError {
    /// Whether this is a Redis failure of the connection class: the store
    /// was not reached or its connection failed.
    pub fn is_connection_failure(&self) -> bool {
        matches!(
            self,
            Self::Redis {
                class: RedisFailure::Connection,
                ..
            }
        )
    }
}

/// Whether a transport's uses of a Redis keep that Redis's reachability
/// record in [`instrukt_core::home::Home::redis_reachability_db_file`],
/// isolated from the state database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reachability {
    /// Each background use that succeeds or fails to reach the Redis updates
    /// its reachability record on transitions.
    Recorded,
    /// Interactive or inspection uses write no reachability record and take no
    /// reachability lock.
    Unrecorded,
}

/// The cluster Redis the fleet query, history and sign-in returns use.
#[derive(Debug, Clone)]
pub struct ScopedTransport {
    cluster: Arc<Endpoint>,
}

impl ScopedTransport {
    /// Cluster-only consumers neither resolve local credentials nor create local scopes.
    pub fn cluster_only(
        config: &Configuration,
        state: &RunnerState,
    ) -> Result<Self, TransportError> {
        Self::cluster_with(config, state, Reachability::Recorded)
    }

    /// A cluster-only transport whose uses keep, or do not keep, the
    /// cluster Redis's reachability record.
    pub fn cluster_with(
        config: &Configuration,
        state: &RunnerState,
        reachability: Reachability,
    ) -> Result<Self, TransportError> {
        let endpoint = Arc::new(
            Endpoint::new(&config.cluster_redis()?, "cluster", state)?
                .with_reachability(reachability),
        );
        Ok(Self { cluster: endpoint })
    }

    /// The cluster Redis; its callers name the cluster scope.
    pub(crate) fn endpoint(&self, _scope: EventScope) -> &Arc<Endpoint> {
        &self.cluster
    }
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

    /// Publishes an ingress fact under its claim: the stream stores one
    /// message per claim and drops a repeat. A publication whose answer was
    /// lost may have been stored: the provider's retry is then dropped as a
    /// repeat and answered as accepted, so it never stores a second message
    /// nor leaves a claim that swallows the retry.
    pub fn publish_claimed(
        &self,
        event: &EventEnvelope,
        claim: &str,
    ) -> Result<TransportCoordinate, TransportError> {
        let identity = format!("claim:{}", crate::events::occurrence_id(&[claim]));
        self.prepare(EventScope::Cluster)?;
        self.append(EventScope::Cluster, &identity, event)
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
        let pending = log.unconfirmed()?;
        std::thread::scope(|threads| {
            for scope in [EventScope::Local, EventScope::Cluster] {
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
