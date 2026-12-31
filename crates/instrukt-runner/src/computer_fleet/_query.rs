//! The requester half of the fleet query: opening, the cluster endpoint with
//! the fleet's stream in place, the request envelope, one combined wait for
//! every computer asked, and what was observed for each.
//!
//! A request on the baseline protocol requiring nothing travels in the flat
//! form every earlier build reads; any other travels in the structured form,
//! which builds before compatibility cannot read and so never answer. A
//! peer known from the membership record to be incompatible is not asked,
//! and a peer's refusal is read here, so every consumer gets one outcome
//! naming which side is outdated
//! (`project/instrukt/spec/feature/runner/computer-fleet-compatibility`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_nats::HeaderMap;
use async_nats::jetstream::{self, AckKind, consumer, stream};
use instrukt_core::config::{ConfigError, Configuration};
use instrukt_core::machine::{self, MachineId};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::_compatibility::{
    BASELINE_PROTOCOL_VERSION, Capability, ENVELOPE, LOCAL_PROTOCOL_VERSION, MAX_REQUIRED, REFUSAL,
    RefusalKind, WireRefusal, is_diagnostic,
};
use super::_members::{Compatibility, Members, MembersUnread};
use crate::transport::EventScope;
use crate::transport::nats::{self, NatsClient, NatsEndpoints, NatsError};

/// How long a request lives, and the longest a consumer may wait.
pub(crate) const REQUEST_LIFETIME: Duration = Duration::from_secs(120);

/// The longest deadline a consumer may ask with.
pub const MAX_DEADLINE: Duration = REQUEST_LIFETIME;

/// How long after a query began it still waits for computers that are away:
/// time for one that just came back, or whose clock is far behind, to answer.
const AWAY_WAIT: Duration = Duration::from_secs(10);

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
    /// No answer came, and the membership record shows its runner had
    /// stopped keeping its entry before it was asked.
    Away,
    /// It was not asked, or it refused, because the two computers cannot
    /// honour each other's request.
    Incompatible(CompatibilityRefusal),
}

/// Which side of a refused interaction is outdated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutdatedSide {
    /// This computer.
    Local,
    /// The computer asked.
    Peer,
}

/// Why two computers cannot honour each other's request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatibilityRefusal {
    /// They speak different wire protocols.
    Protocol {
        outdated: OutdatedSide,
        local: u32,
        peer: u32,
    },
    /// The peer lacks capabilities the request requires.
    MissingCapability { missing: Vec<Capability> },
    /// What the peer says of its compatibility cannot be read; no side is
    /// named.
    UnreadablePeerMetadata,
}

impl CompatibilityRefusal {
    /// The outdated side, when one can be named.
    pub fn outdated(&self) -> Option<OutdatedSide> {
        match self {
            Self::Protocol { outdated, .. } => Some(*outdated),
            Self::MissingCapability { .. } => Some(OutdatedSide::Peer),
            Self::UnreadablePeerMetadata => None,
        }
    }
}

/// What a query requires of the computers it asks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueryRequirements {
    pub required_capabilities: Vec<Capability>,
}

impl QueryRequirements {
    /// Nothing required: the flat form every build reads.
    pub fn baseline() -> Self {
        Self::default()
    }

    fn is_baseline(&self) -> bool {
        self.required_capabilities.is_empty() && LOCAL_PROTOCOL_VERSION == BASELINE_PROTOCOL_VERSION
    }
}

/// How a query is asked beyond its payload.
#[derive(Debug, Clone, Default)]
pub struct QueryOptions<'a> {
    pub requirements: QueryRequirements,
    /// The membership record as the consumer already read it; a query
    /// requiring more than the baseline reads it itself when not given.
    pub members: Option<&'a Members>,
    /// The asking computer's time, against which `members` shows who is
    /// away; without it nobody is taken to be.
    pub now: Option<jiff::Timestamp>,
}

/// Until when answers are awaited.
#[derive(Clone, Copy)]
struct Waits {
    /// For a computer that is running, as far as is known.
    answers: Instant,
    /// For computers that are away, once every other one has answered.
    away: Instant,
}

impl Waits {
    /// Until when to wait for the computers in `pending`, those in `away`
    /// being away.
    fn until<'a>(
        self,
        mut pending: impl Iterator<Item = &'a MachineId>,
        away: &BTreeSet<MachineId>,
    ) -> Instant {
        if pending.all(|computer| away.contains(computer)) {
            self.away.min(self.answers)
        } else {
            self.answers
        }
    }
}

/// The protocol mismatch between this computer and a peer on `peer`, with
/// the outdated side.
fn mismatch(peer: u32) -> Option<CompatibilityRefusal> {
    let outdated = match peer.cmp(&LOCAL_PROTOCOL_VERSION) {
        std::cmp::Ordering::Greater => OutdatedSide::Local,
        std::cmp::Ordering::Less => OutdatedSide::Peer,
        std::cmp::Ordering::Equal => return None,
    };
    Some(CompatibilityRefusal::Protocol {
        outdated,
        local: LOCAL_PROTOCOL_VERSION,
        peer,
    })
}

/// Whether a peer whose entry says `compatibility` can be asked a query
/// with `requirements`. An entry advertising nothing is the baseline
/// protocol with no capability; an unreadable one is still asked a baseline
/// query, its own answer deciding.
fn preflight(
    compatibility: &Compatibility,
    requirements: &QueryRequirements,
) -> Result<(), CompatibilityRefusal> {
    let (protocol, capabilities) = match compatibility {
        Compatibility::Advertised(advertised) => (
            advertised.protocol_version,
            advertised.capabilities.as_slice(),
        ),
        Compatibility::Absent => (BASELINE_PROTOCOL_VERSION, [].as_slice()),
        Compatibility::Unreadable if requirements.is_baseline() => return Ok(()),
        Compatibility::Unreadable => return Err(CompatibilityRefusal::UnreadablePeerMetadata),
    };
    if let Some(refusal) = mismatch(protocol) {
        return Err(refusal);
    }
    let missing: Vec<Capability> = requirements
        .required_capabilities
        .iter()
        .filter(|required| !capabilities.contains(required))
        .cloned()
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(CompatibilityRefusal::MissingCapability { missing })
    }
}

/// A request's body: the flat form for a baseline query, else the
/// structured form, which carries no top-level reply place or expiry.
fn frame<P: Serialize>(
    reply: String,
    payload: &P,
    expires: i64,
    requirements: &QueryRequirements,
) -> Result<Vec<u8>, serde_json::Error> {
    if requirements.is_baseline() {
        return serde_json::to_vec(&Envelope {
            reply,
            payload,
            expires,
        });
    }
    let envelope = serde_json::json!({
        "reply": reply,
        "expires": expires,
        "protocol_version": LOCAL_PROTOCOL_VERSION,
        "required_capabilities": requirements.required_capabilities,
        "payload": payload,
    });
    let mut body = Map::new();
    body.insert(ENVELOPE.to_owned(), envelope);
    serde_json::to_vec(&body)
}

/// What a reply `body` to a request on protocol `requested` says: a peer's
/// refusal, read within its bounds and attributed, or else its answer as it
/// arrived. A refusal that cannot be read names no side.
fn read_reply(body: &[u8], requested: u32) -> Outcome {
    let refusal = serde_json::from_slice::<Map<String, Value>>(body)
        .ok()
        .and_then(|mut fields| fields.remove(REFUSAL));
    match refusal {
        None => Outcome::Answered(String::from_utf8_lossy(body).into_owned()),
        Some(refusal) => Outcome::Incompatible(
            attribute(refusal, requested).unwrap_or(CompatibilityRefusal::UnreadablePeerMetadata),
        ),
    }
}

/// `refusal` attributed against the `requested` protocol, when it is
/// within its bounds and consistent.
fn attribute(refusal: Value, requested: u32) -> Option<CompatibilityRefusal> {
    let refusal: WireRefusal = serde_json::from_value(refusal).ok()?;
    if !is_diagnostic(&refusal.diagnostic)
        || refusal.missing_capabilities.len() > MAX_REQUIRED
        || refusal.responder_protocol_version < 1
    {
        return None;
    }
    tracing::debug!(event = "computer_fleet_refusal_read", diagnostic = %refusal.diagnostic);
    let responder = refusal.responder_protocol_version;
    match refusal.kind {
        RefusalKind::ProtocolIncompatible => {
            let outdated = match responder.cmp(&requested) {
                std::cmp::Ordering::Greater => OutdatedSide::Local,
                std::cmp::Ordering::Less => OutdatedSide::Peer,
                std::cmp::Ordering::Equal => return None,
            };
            Some(CompatibilityRefusal::Protocol {
                outdated,
                local: requested,
                peer: responder,
            })
        }
        RefusalKind::MissingCapability if !refusal.missing_capabilities.is_empty() => {
            Some(CompatibilityRefusal::MissingCapability {
                missing: refusal.missing_capabilities,
            })
        }
        RefusalKind::MissingCapability => None,
    }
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

    /// The cluster endpoint for an exchange that keeps nothing there.
    pub fn client(&self) -> Result<NatsClient, NatsError> {
        self.endpoint()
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

    /// Asks each of `computers` with `payload` as a baseline request of
    /// `kind`, as [`Self::ask_with`] does with no options.
    pub fn ask<P: Serialize>(
        &self,
        kind: Kind,
        computers: &[MachineId],
        payload: &P,
        deadline: Duration,
    ) -> Result<BTreeMap<MachineId, Outcome>, AskError> {
        self.ask_with(kind, computers, payload, deadline, QueryOptions::default())
    }

    /// Asks each of `computers` with `payload` as a request of `kind`, and
    /// waits for all their answers together until each has answered or
    /// `deadline` (at most [`MAX_DEADLINE`]) has passed. Returns what was
    /// observed for every computer asked, by computer. A computer that is away
    /// is asked too, but holds the wait up for no more than the first
    /// [`AWAY_WAIT`]. The consumer leaves
    /// its own computer out: it is never asked through the store. A computer
    /// the membership record shows cannot honour the request is not asked.
    pub fn ask_with<P: Serialize>(
        &self,
        kind: Kind,
        computers: &[MachineId],
        payload: &P,
        deadline: Duration,
        options: QueryOptions<'_>,
    ) -> Result<BTreeMap<MachineId, Outcome>, AskError> {
        let began = Instant::now();
        let waits = Waits {
            answers: began + deadline.min(MAX_DEADLINE),
            away: began + AWAY_WAIT,
        };
        let QueryOptions {
            requirements,
            members,
            now,
        } = options;
        let everyone = |outcome: Outcome, computers: &[MachineId]| {
            computers
                .iter()
                .map(|computer| (computer.clone(), outcome.clone()))
                .collect()
        };
        let read;
        let members = match members {
            Some(members) => Some(members),
            None if requirements.is_baseline() => None,
            // A gated query asks nobody without the record to check against.
            None => match self.members() {
                Ok(members) => {
                    read = members;
                    Some(&read)
                }
                Err(MembersUnread::Unreachable) => {
                    return Ok(everyone(Outcome::Unreachable, computers));
                }
                Err(MembersUnread::Refused) => {
                    return Ok(everyone(Outcome::NotDelivered, computers));
                }
            },
        };
        let mut observed = BTreeMap::new();
        let mut away = BTreeSet::new();
        // Each request by its reply place, with the computer it is for.
        let mut requests: BTreeMap<String, (MachineId, Vec<u8>)> = BTreeMap::new();
        for computer in computers {
            if observed.contains_key(computer)
                || requests.values().any(|(asked, _)| asked == computer)
            {
                continue;
            }
            let entry = members.and_then(|members| {
                members
                    .members
                    .iter()
                    .find(|member| member.computer == *computer)
            });
            if let Some(Err(refusal)) =
                entry.map(|member| preflight(&member.compatibility, &requirements))
            {
                tracing::warn!(event = "computer_fleet_incompatible", kind = kind.name, %computer, ?refusal);
                observed.insert(computer.clone(), Outcome::Incompatible(refusal));
                continue;
            }
            if let (Some(member), Some(now)) = (entry, now)
                && member.last_seen.is_away(now)
            {
                away.insert(computer.clone());
            }
            let reply = kind.reply(&machine::random_hex(16).map_err(AskError::Random)?);
            let expires = jiff::Timestamp::now().as_second()
                + i64::try_from(REQUEST_LIFETIME.as_secs()).unwrap_or(i64::MAX);
            let request = frame(reply.clone(), payload, expires, &requirements)?;
            requests.insert(reply, (computer.clone(), request));
        }
        if requests.is_empty() {
            return Ok(observed);
        }
        let asked: Vec<MachineId> = requests
            .values()
            .map(|(computer, _)| computer.clone())
            .collect();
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
                observed.extend(everyone(Outcome::Unreachable, &asked));
                return Ok(observed);
            }
            Err(error) => {
                tracing::warn!(event = "computer_fleet_not_delivered", kind = kind.name, %error);
                observed.extend(everyone(Outcome::NotDelivered, &asked));
                return Ok(observed);
            }
        };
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
            let remaining = waits
                .until(pending.values(), &away)
                .saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match cluster.receive(&mut replies, remaining) {
                Ok(Some(message)) => {
                    if let Some(computer) = pending.remove(message.subject.as_str()) {
                        let outcome = read_reply(&message.payload, LOCAL_PROTOCOL_VERSION);
                        if let Outcome::Incompatible(refusal) = &outcome {
                            tracing::warn!(event = "computer_fleet_refused", kind = kind.name, %computer, ?refusal);
                        }
                        observed.insert(computer, outcome);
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
            let outcome = match &unanswered {
                Outcome::NoAnswer if away.contains(&computer) => Outcome::Away,
                other => other.clone(),
            };
            observed.insert(computer, outcome);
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
    use super::super::_compatibility::{Advertisement, Capability};
    use super::super::_members::Compatibility;
    use super::{
        CompatibilityRefusal, EVALUATION, HISTORY, Outcome, OutdatedSide, QueryRequirements, Waits,
        frame, preflight, read_reply,
    };
    use instrukt_core::machine::MachineId;
    use serde::{Deserialize, Serialize};
    use serde_json::{Map, Value, json};
    use std::collections::BTreeSet;
    use std::time::{Duration, Instant};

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

    /// A request as builds before compatibility read it, of any kind: its
    /// reply place and expiry at the top, the kind's fields beside them.
    #[derive(Debug, Deserialize)]
    struct PreCompatibilityEnvelope {
        reply: String,
        #[serde(flatten)]
        payload: Map<String, Value>,
        expires: i64,
    }

    fn gated() -> QueryRequirements {
        QueryRequirements {
            required_capabilities: vec![Capability::parse("fleet.later.lock").unwrap()],
        }
    }

    #[test]
    fn only_computers_that_are_away_end_the_wait_early() {
        let id = |id: &str| MachineId::parse(id).unwrap();
        let (running, gone) = (id("aaaaaaaaaaaaaaaa"), id("bbbbbbbbbbbbbbbb"));
        let began = Instant::now();
        let waits = Waits {
            answers: began + Duration::from_secs(120),
            away: began + Duration::from_secs(10),
        };
        let away = BTreeSet::from([gone.clone()]);
        assert_eq!(
            waits.until([&running, &gone].into_iter(), &away),
            waits.answers
        );
        assert_eq!(waits.until([&gone].into_iter(), &away), waits.away);
    }

    #[test]
    fn a_shorter_deadline_also_ends_the_wait_for_computers_that_are_away() {
        let gone = MachineId::parse("bbbbbbbbbbbbbbbb").unwrap();
        let began = Instant::now();
        let waits = Waits {
            answers: began + Duration::from_secs(2),
            away: began + Duration::from_secs(10),
        };
        let away = BTreeSet::from([gone.clone()]);
        assert_eq!(waits.until([&gone].into_iter(), &away), waits.answers);
    }

    #[test]
    fn a_baseline_history_request_is_the_json_older_builds_read() {
        let (reply, query, limit, expires) = (
            HISTORY.reply("0123456789abcdef0123456789abcdef"),
            "sentinel query".to_owned(),
            20,
            1_900_000_120,
        );
        let payload = HistoryPayload {
            query: query.clone(),
            limit,
        };
        let request = frame(
            reply.clone(),
            &payload,
            expires,
            &QueryRequirements::baseline(),
        );
        assert_eq!(
            serde_json::from_slice::<OlderBuildsQuery>(&request.unwrap()).unwrap(),
            OlderBuildsQuery {
                reply,
                query,
                limit,
                expires,
            }
        );
    }

    #[test]
    fn a_gated_request_cannot_be_read_by_builds_before_compatibility() {
        let evaluation = json!({"format": 1});
        let baseline = frame(
            EVALUATION.reply("0"),
            &evaluation,
            7,
            &QueryRequirements::baseline(),
        )
        .unwrap();
        let read: PreCompatibilityEnvelope = serde_json::from_slice(&baseline).unwrap();
        assert_eq!(
            (read.reply, read.expires, Value::Object(read.payload)),
            (EVALUATION.reply("0"), 7, evaluation.clone())
        );
        let history = HistoryPayload {
            query: "q".into(),
            limit: 20,
        };
        let history = frame(HISTORY.reply("0"), &history, 7, &gated()).unwrap();
        let evaluation = frame(EVALUATION.reply("0"), &evaluation, 7, &gated()).unwrap();
        assert!(serde_json::from_slice::<PreCompatibilityEnvelope>(&history).is_err());
        assert!(serde_json::from_slice::<PreCompatibilityEnvelope>(&evaluation).is_err());
    }

    fn advertising(protocol: u32, capabilities: &[&str]) -> Compatibility {
        Compatibility::Advertised(Advertisement {
            protocol_version: protocol,
            capabilities: capabilities
                .iter()
                .map(|name| Capability::parse(name).unwrap())
                .collect(),
            ..Advertisement::default()
        })
    }

    #[test]
    fn a_peer_on_a_newer_protocol_finds_this_computer_outdated() {
        assert_eq!(
            preflight(&advertising(2, &[]), &QueryRequirements::baseline()),
            Err(CompatibilityRefusal::Protocol {
                outdated: OutdatedSide::Local,
                local: 1,
                peer: 2
            })
        );
    }

    #[test]
    fn a_peer_on_an_older_protocol_is_outdated() {
        assert_eq!(
            preflight(&advertising(0, &[]), &QueryRequirements::baseline())
                .unwrap_err()
                .outdated(),
            Some(OutdatedSide::Peer)
        );
    }

    #[test]
    fn a_peer_advertising_without_a_required_capability_is_outdated() {
        assert_eq!(
            preflight(&advertising(1, &["fleet.query.negotiation"]), &gated()),
            Err(CompatibilityRefusal::MissingCapability {
                missing: gated().required_capabilities
            })
        );
    }

    #[test]
    fn a_peer_advertising_nothing_lacks_every_required_capability() {
        assert_eq!(
            preflight(&Compatibility::Absent, &gated()),
            Err(CompatibilityRefusal::MissingCapability {
                missing: gated().required_capabilities
            })
        );
    }

    #[test]
    fn a_peer_advertising_nothing_is_asked_a_baseline_query() {
        assert_eq!(
            preflight(&Compatibility::Absent, &QueryRequirements::baseline()),
            Ok(())
        );
    }

    #[test]
    fn a_peer_with_unreadable_metadata_is_asked_a_baseline_query() {
        assert_eq!(
            preflight(&Compatibility::Unreadable, &QueryRequirements::baseline()),
            Ok(())
        );
    }

    #[test]
    fn a_peer_with_unreadable_metadata_is_not_asked_a_gated_query() {
        assert_eq!(
            preflight(&Compatibility::Unreadable, &gated()),
            Err(CompatibilityRefusal::UnreadablePeerMetadata)
        );
    }

    /// The outcome of a reply carrying `refusal` to a protocol-1 request.
    fn refused(refusal: Value) -> Outcome {
        read_reply(
            &serde_json::to_vec(&json!({"instrukt_fleet_refusal": refusal})).unwrap(),
            1,
        )
    }

    #[test]
    fn a_refusal_from_a_newer_responder_finds_this_computer_outdated() {
        assert_eq!(
            refused(json!({"version": 1, "kind": "protocol_incompatible",
                "responder_protocol_version": 2, "requested_protocol_version": 1,
                "missing_capabilities": [], "diagnostic": "newer"})),
            Outcome::Incompatible(CompatibilityRefusal::Protocol {
                outdated: OutdatedSide::Local,
                local: 1,
                peer: 2
            })
        );
    }

    #[test]
    fn a_refusal_from_an_older_responder_finds_it_outdated() {
        let outcome = read_reply(
            &serde_json::to_vec(&json!({"instrukt_fleet_refusal": {"version": 1,
                "kind": "protocol_incompatible", "responder_protocol_version": 1,
                "diagnostic": "older"}}))
            .unwrap(),
            2,
        );
        let Outcome::Incompatible(refusal) = outcome else {
            panic!("not refused: {outcome:?}");
        };
        assert_eq!(refusal.outdated(), Some(OutdatedSide::Peer));
    }

    #[test]
    fn a_missing_capability_refusal_names_exactly_what_is_missing() {
        assert_eq!(
            refused(json!({"version": 1, "kind": "missing_capability",
                "responder_protocol_version": 1, "missing_capabilities": ["fleet.later.lock"],
                "diagnostic": "missing"})),
            Outcome::Incompatible(CompatibilityRefusal::MissingCapability {
                missing: gated().required_capabilities
            })
        );
    }

    #[test]
    fn a_refusal_of_an_unknown_kind_names_no_side() {
        assert_eq!(
            refused(
                json!({"version": 1, "kind": "later", "responder_protocol_version": 1,
                "diagnostic": "x"})
            ),
            Outcome::Incompatible(CompatibilityRefusal::UnreadablePeerMetadata)
        );
    }

    #[test]
    fn a_refusal_with_an_oversized_diagnostic_names_no_side() {
        assert_eq!(
            refused(json!({"version": 1, "kind": "protocol_incompatible",
                "responder_protocol_version": 2, "diagnostic": "x".repeat(201)})),
            Outcome::Incompatible(CompatibilityRefusal::UnreadablePeerMetadata)
        );
    }

    #[test]
    fn a_refusal_naming_too_many_missing_capabilities_names_no_side() {
        let missing: Vec<String> = (0..65).map(|n| format!("fleet.cap{n}")).collect();
        assert_eq!(
            refused(json!({"version": 1, "kind": "missing_capability",
                "responder_protocol_version": 1, "missing_capabilities": missing,
                "diagnostic": "x"})),
            Outcome::Incompatible(CompatibilityRefusal::UnreadablePeerMetadata)
        );
    }

    #[test]
    fn a_protocol_refusal_on_the_requested_protocol_names_no_side() {
        assert_eq!(
            refused(json!({"version": 1, "kind": "protocol_incompatible",
                "responder_protocol_version": 1, "diagnostic": "x"})),
            Outcome::Incompatible(CompatibilityRefusal::UnreadablePeerMetadata)
        );
    }

    #[test]
    fn a_missing_capability_refusal_naming_nothing_names_no_side() {
        assert_eq!(
            refused(json!({"version": 1, "kind": "missing_capability",
                "responder_protocol_version": 1, "missing_capabilities": [], "diagnostic": "x"})),
            Outcome::Incompatible(CompatibilityRefusal::UnreadablePeerMetadata)
        );
    }

    #[test]
    fn an_ordinary_answer_arrives_as_it_was_sent() {
        let body = br#"{"matches":[],"failures":[]}"#;
        assert_eq!(
            read_reply(body, 1),
            Outcome::Answered(String::from_utf8_lossy(body).into_owned())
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
