//! The requester half of the fleet query: opening, the cluster endpoint with
//! the fleet's stream in place, the request envelope, one combined wait for
//! every computer asked, and what was observed for each.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_nats::HeaderMap;
use async_nats::jetstream::{self, AckKind, consumer, stream};
use instrukt_core::config::{ConfigError, Configuration};
use instrukt_core::machine::{self, MachineId};
use serde::{Deserialize, Serialize};

use crate::transport::EventScope;
use crate::transport::nats::{self, NatsClient, NatsEndpoints, NatsError};

/// How long a request lives, and the longest a consumer may wait.
pub(crate) const REQUEST_LIFETIME: Duration = Duration::from_secs(120);

/// The longest deadline a consumer may ask with.
pub const MAX_DEADLINE: Duration = REQUEST_LIFETIME;

/// The stream on the cluster endpoint that holds every kind's requests until
/// the computer each names takes it.
const STREAM: &str = "INSTRUKT_FLEET";

/// A query kind: the name its requests and reply places travel under. Each
/// kind travels on its own per-computer queue, so a computer meets only the
/// requests of the kinds it answers and a build that does not know a kind
/// never takes one of its requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind {
    name: &'static str,
}

/// Merged history search.
pub(crate) const HISTORY: Kind = Kind { name: "history" };

/// The evaluation report's computer answers.
pub const EVALUATION: Kind = Kind { name: "eval" };

impl Kind {
    /// Where requests of this kind wait for `computer`.
    fn queue(self, computer: &MachineId) -> String {
        format!("instrukt.fleet.{}.req.{computer}", self.name)
    }

    /// The reply place of this kind named by `id`.
    fn reply(self, id: &str) -> String {
        format!("instrukt.fleet.{}.reply.{id}", self.name)
    }

    /// Whether `place` is a reply place of this kind; nothing else is ever
    /// written to by a computer answering.
    pub(crate) fn is_reply_place(self, place: &str) -> bool {
        place
            .strip_prefix("instrukt.fleet.")
            .and_then(|rest| rest.strip_prefix(self.name))
            .and_then(|rest| rest.strip_prefix(".reply."))
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    /// The name of the durable consumer of this kind's requests for `computer`.
    fn durable(self, computer: &MachineId) -> String {
        format!("fleet-{}-{computer}", self.name)
    }

    /// The durable consumer of this kind's requests for `computer`, which
    /// `instrukt run` and `instrukt tick` share: a work queue admits one
    /// consumer per subject.
    fn consumer(self, computer: &MachineId) -> consumer::pull::Config {
        consumer::pull::Config {
            durable_name: Some(self.durable(computer)),
            filter_subject: self.queue(computer),
            ack_policy: consumer::AckPolicy::Explicit,
            deliver_policy: consumer::DeliverPolicy::All,
            ..Default::default()
        }
    }
}

/// A request as it travels: its reply place and expiry around the kind's
/// own payload, whose fields stand beside them.
#[derive(Serialize, Deserialize)]
pub(crate) struct Envelope<P> {
    pub reply: String,
    #[serde(flatten)]
    pub payload: P,
    /// Unix seconds after which the request is left unanswered.
    pub expires: i64,
}

/// Why the query cannot start, for the whole query and before any computer
/// is asked.
#[derive(Debug)]
pub enum Unopened {
    /// No cluster endpoint is configured on this computer.
    NotConfigured,
    /// A cluster endpoint is configured but cannot be used: its address or
    /// the key it refers to cannot be resolved, or is invalid.
    Unusable(ConfigError),
}

/// The fleet query over this computer's cluster NATS endpoint.
#[derive(Clone)]
pub struct Fleet {
    endpoints: Arc<NatsEndpoints>,
}

/// Opens the fleet query on `config`'s cluster endpoint. This is the one
/// reading of whether a cluster endpoint is configured: settings that are
/// present but cannot be used are never treated as absent.
pub fn open(config: &Configuration) -> Result<Fleet, Unopened> {
    match config.nats_declaration() {
        Ok(None) => Err(Unopened::NotConfigured),
        Ok(Some(_)) => config
            .nats()
            .map(|settings| Fleet {
                endpoints: Arc::new(NatsEndpoints::new(settings)),
            })
            .map_err(Unopened::Unusable),
        Err(error) => Err(Unopened::Unusable(error)),
    }
}

/// What the query observed for one computer asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Its answer, as it arrived.
    Answered(String),
    /// The store could not be reached when the query began.
    Unreachable,
    /// The store refused the request, or failed while it was sent.
    NotDelivered,
    /// The store failed while the answer was awaited.
    StoreFailed,
    /// No answer came before the deadline.
    NoAnswer,
}

/// What stops a request from being formed on this computer.
#[derive(Debug, thiserror::Error)]
pub enum AskError {
    #[error("no random reply place could be drawn: {0}")]
    Random(std::io::Error),
    #[error("the request could not be encoded: {0}")]
    Encode(#[from] serde_json::Error),
}

impl Fleet {
    /// The cluster endpoint as it is, nothing made sure of.
    pub(super) fn endpoint(&self) -> Result<NatsClient, NatsError> {
        self.endpoints.endpoint(EventScope::Cluster)
    }

    /// The cluster endpoint, the fleet's stream made sure of.
    pub(crate) fn cluster(&self) -> Result<NatsClient, NatsError> {
        let cluster = self.endpoint()?;
        cluster.ensure_stream(stream::Config {
            name: STREAM.into(),
            subjects: vec!["instrukt.fleet.*.req.*".into()],
            retention: stream::RetentionPolicy::WorkQueue,
            max_age: REQUEST_LIFETIME,
            ..Default::default()
        })?;
        Ok(cluster)
    }

    /// Installation's check that the cluster endpoint serves the fleet query
    /// for this computer's key: the request stream and the membership bucket
    /// provisioned, one probe each; with `inspect`, JetStream answering it.
    pub(crate) fn prepare(&self, inspect: bool) -> Result<(), NatsError> {
        if inspect {
            return self.endpoint()?.health();
        }
        super::_members::provision(&self.cluster()?)
    }

    /// Asks each of `computers` with `payload` as a request of `kind`, and
    /// waits for all their answers together until each has answered or
    /// `deadline` (at most [`MAX_DEADLINE`]) has passed. Returns what was
    /// observed for every computer asked, by computer. The consumer leaves
    /// its own computer out: it is never asked through the store.
    pub fn ask<P: Serialize>(
        &self,
        kind: Kind,
        computers: &[MachineId],
        payload: &P,
        deadline: Duration,
    ) -> Result<BTreeMap<MachineId, Outcome>, AskError> {
        let deadline = Instant::now() + deadline.min(MAX_DEADLINE);
        // Each request by its reply place, with the computer it is for.
        let mut requests: BTreeMap<String, (MachineId, Vec<u8>)> = BTreeMap::new();
        for computer in computers {
            if requests.values().any(|(asked, _)| asked == computer) {
                continue;
            }
            let reply = kind.reply(&machine::random_hex(16).map_err(AskError::Random)?);
            let request = serde_json::to_vec(&Envelope {
                reply: reply.clone(),
                payload,
                expires: jiff::Timestamp::now().as_second()
                    + i64::try_from(REQUEST_LIFETIME.as_secs()).unwrap_or(i64::MAX),
            })?;
            requests.insert(reply, (computer.clone(), request));
        }
        let everyone = |outcome: Outcome, requests: BTreeMap<_, (MachineId, _)>| {
            requests
                .into_values()
                .map(|(computer, _)| (computer, outcome.clone()))
                .collect()
        };
        if requests.is_empty() {
            return Ok(BTreeMap::new());
        }
        // Listening at every reply place of the kind before any request is
        // sent, so no answer comes before its asker listens; another asker's
        // reply places are passed over.
        let listening = self.cluster().and_then(|cluster| {
            let replies = cluster.subscribe(&format!("instrukt.fleet.{}.reply.*", kind.name))?;
            Ok((cluster, replies))
        });
        let (cluster, mut replies) = match listening {
            Ok(listening) => listening,
            // The store could not be reached at all: nobody is asked.
            Err(error) if error.is_unreachable() => {
                tracing::warn!(event = "computer_fleet_unreachable", kind = kind.name, %error);
                return Ok(everyone(Outcome::Unreachable, requests));
            }
            Err(error) => {
                tracing::warn!(event = "computer_fleet_not_delivered", kind = kind.name, %error);
                return Ok(everyone(Outcome::NotDelivered, requests));
            }
        };
        let mut observed = BTreeMap::new();
        let mut pending: BTreeMap<String, MachineId> = BTreeMap::new();
        for (reply, (computer, request)) in requests {
            match cluster.publish(&kind.queue(&computer), HeaderMap::new(), request) {
                Ok(_) => {
                    pending.insert(reply, computer);
                }
                Err(error) => {
                    tracing::warn!(event = "computer_fleet_not_delivered", kind = kind.name, %computer, %error);
                    observed.insert(computer, Outcome::NotDelivered);
                }
            }
        }
        // Wait on all replies together: a missing computer cannot hide a
        // healthy one's answer.
        let mut unanswered = Outcome::NoAnswer;
        while !pending.is_empty() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match cluster.receive(&mut replies, remaining) {
                Ok(Some(message)) => {
                    if let Some(computer) = pending.remove(message.subject.as_str()) {
                        let answer = String::from_utf8_lossy(&message.payload).into_owned();
                        observed.insert(computer, Outcome::Answered(answer));
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(event = "computer_fleet_wait_failed", kind = kind.name, %error);
                    unanswered = Outcome::StoreFailed;
                    break;
                }
            }
        }
        for computer in pending.into_values() {
            observed.insert(computer, unanswered.clone());
        }
        Ok(observed)
    }
}

/// `kind`'s requests for `computer` on the cluster endpoint: its consumer
/// made sure of, and how many requests wait there now.
pub(crate) fn waiting(
    cluster: &NatsClient,
    kind: Kind,
    computer: &MachineId,
) -> Result<u64, NatsError> {
    Ok(cluster
        .ensure_consumer(STREAM, kind.consumer(computer))?
        .num_pending)
}

/// Up to `max` of `kind`'s requests for `computer`: those waiting now, or
/// with `patience`, the first arriving within it.
pub(crate) fn take(
    cluster: &NatsClient,
    kind: Kind,
    computer: &MachineId,
    max: usize,
    patience: Option<Duration>,
) -> Result<Vec<jetstream::Message>, NatsError> {
    cluster.fetch(STREAM, &kind.durable(computer), max, patience)
}

/// Takes `request` off its queue for good.
pub(crate) fn settle(request: &jetstream::Message) -> Result<(), NatsError> {
    nats::acknowledge(request, AckKind::Ack)
}

#[cfg(test)]
mod tests {
    use super::{EVALUATION, Envelope, HISTORY};
    use serde::{Deserialize, Serialize};

    #[derive(Serialize)]
    struct HistoryPayload {
        query: String,
        limit: usize,
    }

    /// A history request as builds before the fleet query read it: these
    /// four fields and no others.
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct OlderBuildsQuery {
        reply: String,
        query: String,
        limit: usize,
        expires: i64,
    }

    #[test]
    fn a_history_request_is_the_json_older_builds_read() {
        let (reply, query, limit, expires) = (
            HISTORY.reply("0123456789abcdef0123456789abcdef"),
            "sentinel query".to_owned(),
            20,
            1_900_000_120,
        );
        let request = serde_json::to_string(&Envelope {
            reply: reply.clone(),
            payload: HistoryPayload {
                query: query.clone(),
                limit,
            },
            expires,
        })
        .unwrap();
        assert_eq!(
            serde_json::from_str::<OlderBuildsQuery>(&request).unwrap(),
            OlderBuildsQuery {
                reply,
                query,
                limit,
                expires,
            }
        );
    }

    #[test]
    fn a_reply_place_is_the_kinds_prefix_and_32_hex_digits() {
        let hex = "0123456789abcdef0123456789ABCDEF";
        assert!(HISTORY.is_reply_place(&format!("instrukt.fleet.history.reply.{hex}")));
        assert!(EVALUATION.is_reply_place(&format!("instrukt.fleet.eval.reply.{hex}")));
        for place in [
            format!("instrukt.fleet.eval.reply.{hex}"),
            format!("instrukt.fleet.history.reply.{hex}0"),
            format!("instrukt.fleet.history.reply.{}", &hex[1..]),
            "instrukt.fleet.history.reply.0123456789abcdef0123456789abcdeg".to_owned(),
            format!("instrukt.fleet.history.req.{hex}"),
            format!("instrukt.fleet.historyx.reply.{hex}"),
            format!("other.instrukt.fleet.history.reply.{hex}"),
        ] {
            assert!(!HISTORY.is_reply_place(&place), "{place}");
        }
    }
}
