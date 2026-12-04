//! The answering half of the fleet query: a responder thread per query kind
//! in the long-lived runner, and the one answer path every answering place
//! shares. A request comes in the flat form, on the baseline protocol with
//! nothing required, or in the structured form naming its protocol and the
//! capabilities it requires; one this computer cannot honour is refused at
//! once (`project/instrukt/spec/feature/runner/computer-fleet-compatibility`).

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::Duration;

use async_nats::jetstream;
use instrukt_core::home::Home;
use instrukt_core::machine::{self, MachineId};
use serde_json::{Map, Value};

use super::_compatibility::{
    BASELINE_PROTOCOL_VERSION, Capability, ENVELOPE, LOCAL_PROTOCOL_VERSION, MAX_REQUIRED,
    WireRefusal, supported,
};
use super::_failure::FailureRecorder;
use super::_query::{Fleet, Kind, settle, take, waiting};
use crate::transport::{NatsClient, NatsError};

/// How long one poll waits for a request.
const POLL_WAIT: Duration = Duration::from_secs(1);

/// What a kind supplies to the responder that carries its requests.
pub(crate) trait Answering: Send + 'static {
    /// Whether this computer still answers the kind; `Ok(false)` ends the
    /// responder. A reason it cannot be read is logged and asked again.
    fn enabled(&self) -> Result<bool, String> {
        Ok(true)
    }
    /// Whether the kind's payload fields are of a request it answers.
    fn accepts(&self, _payload: &Map<String, Value>) -> bool {
        true
    }
    /// The answer to a request, as it travels.
    fn answer(&self, payload: Map<String, Value>) -> Result<String, serde_json::Error>;
    /// Work beside answering, run from the poll loop on each poll; a failure
    /// takes the responder's store-failure path.
    fn tend(&mut self, _cluster: &NatsClient) -> Result<(), NatsError> {
        Ok(())
    }
    /// A request answered and its answer written, `elapsed` after it was
    /// taken up.
    fn answered(&self, _elapsed: Duration) {}
}

/// How one kind's responder runs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResponderSpec {
    pub kind: Kind,
    /// Its name where its failure is recorded and in logs, and its thread's
    /// name.
    pub worker: &'static str,
}

/// Why one poll of a responder did not succeed.
pub(crate) enum PollError {
    /// The kind is no longer answered here.
    Off,
    /// The cluster endpoint failed: retried after a growing delay, and
    /// recorded while it lasts.
    Transport(NatsError),
    /// A request that cannot be answered, or a reason that cannot be read;
    /// logged, and the responder goes on.
    Invalid(String),
}

impl From<NatsError> for PollError {
    fn from(error: NatsError) -> Self {
        Self::Transport(error)
    }
}

/// Answers one `request` of `kind` taken from this computer's queue: an
/// expired request, one that cannot be read, or one naming a reply place
/// not of the kind's form is left unanswered, and one this computer cannot
/// honour is refused. Every request but one this computer no longer answers
/// leaves the queue once handled.
pub(crate) fn answer_request(
    kind: Kind,
    cluster: &NatsClient,
    answering: &impl Answering,
    request: &jetstream::Message,
) -> Result<(), PollError> {
    let started = std::time::Instant::now();
    let handled = respond(kind, cluster, answering, &request.payload);
    if matches!(handled, Err(PollError::Off | PollError::Transport(_))) {
        return handled.map(|_| ());
    }
    settle(request)?;
    if handled? {
        answering.answered(started.elapsed());
    }
    Ok(())
}

/// What is written for `body`: `Ok(true)` when it was answered, `Ok(false)`
/// when it had expired or was refused.
fn respond(
    kind: Kind,
    cluster: &NatsClient,
    answering: &impl Answering,
    body: &[u8],
) -> Result<bool, PollError> {
    let received = match receive(kind, body, jiff::Timestamp::now().as_second()) {
        Ok(received) => received,
        Err(NotReceived::Expired) => return Ok(false),
        Err(NotReceived::Invalid(reason)) => return Err(PollError::Invalid(reason)),
    };
    if !answering.enabled().map_err(PollError::Invalid)? {
        return Err(PollError::Off);
    }
    match decide(received, |payload| answering.accepts(payload)) {
        Decision::Answer { reply, payload } => {
            let answer = answering
                .answer(payload)
                .map_err(|error| PollError::Invalid(format!("unencodable answer: {error}")))?;
            cluster.send(&reply, answer.into_bytes())?;
            Ok(true)
        }
        Decision::Refuse { reply, refusal } => {
            tracing::warn!(
                event = "fleet_request_refused",
                kind = ?refusal.kind,
                requested_protocol = refusal.requested_protocol_version,
                local_protocol = LOCAL_PROTOCOL_VERSION,
                missing = ?refusal.missing_capabilities,
            );
            let body = refusal
                .body()
                .map_err(|error| PollError::Invalid(format!("unencodable refusal: {error}")))?;
            cluster.send(&reply, body)?;
            Ok(false)
        }
        Decision::Invalid(reason) => Err(PollError::Invalid(reason)),
    }
}

/// A request as read, before this computer decides on it.
#[derive(Debug, PartialEq)]
struct Received {
    reply: String,
    requested_protocol: u32,
    required: Vec<Capability>,
    payload: Map<String, Value>,
}

/// Why a request is left unanswered without a decision.
#[derive(Debug, PartialEq)]
enum NotReceived {
    Expired,
    Invalid(String),
}

/// The structured form's envelope, beside its reply place and expiry.
#[derive(serde::Deserialize)]
struct Requires {
    protocol_version: u32,
    required_capabilities: Vec<Capability>,
    payload: Map<String, Value>,
}

/// `body` read as a request of `kind` at `now` (Unix seconds), in either
/// form: its expiry first, then its reply place, then what it requires, so
/// nothing is ever sent to a place a request forged or let lapse.
fn receive(kind: Kind, body: &[u8], now: i64) -> Result<Received, NotReceived> {
    let invalid = |reason: &str| NotReceived::Invalid(reason.to_owned());
    let mut fields: Map<String, Value> = serde_json::from_slice(body)
        .map_err(|error| invalid(&format!("unreadable request: {error}")))?;
    let (mut fields, structured) = match fields.remove(ENVELOPE) {
        Some(Value::Object(envelope)) => (envelope, true),
        Some(_) => return Err(invalid("unreadable request envelope")),
        None => (fields, false),
    };
    let mut take = |key: &str| {
        fields
            .remove(key)
            .ok_or_else(|| invalid("unreadable request"))
    };
    let (reply, expires) = match (take("reply")?, take("expires")?) {
        (Value::String(reply), Value::Number(expires)) => (reply, expires.as_i64()),
        _ => return Err(invalid("unreadable request")),
    };
    if expires.is_none_or(|expires| expires < now) {
        return Err(NotReceived::Expired);
    }
    if !kind.is_reply_place(&reply) {
        return Err(invalid("invalid request"));
    }
    if !structured {
        return Ok(Received {
            reply,
            requested_protocol: BASELINE_PROTOCOL_VERSION,
            required: Vec::new(),
            payload: fields,
        });
    }
    let requires: Requires = serde_json::from_value(Value::Object(fields))
        .map_err(|error| invalid(&format!("unreadable request envelope: {error}")))?;
    if requires.protocol_version < 1 || requires.required_capabilities.len() > MAX_REQUIRED {
        return Err(invalid("unreadable request envelope"));
    }
    Ok(Received {
        reply,
        requested_protocol: requires.protocol_version,
        required: requires.required_capabilities,
        payload: requires.payload,
    })
}

/// What this computer does with a request it read.
#[derive(Debug, PartialEq)]
enum Decision {
    Answer {
        reply: String,
        payload: Map<String, Value>,
    },
    Refuse {
        reply: String,
        refusal: WireRefusal,
    },
    Invalid(String),
}

/// The decision on `received`: a protocol other than this build's, or a
/// required capability it lacks, is refused before the kind's own check of
/// its payload, `accepts`, ever runs.
fn decide(received: Received, accepts: impl FnOnce(&Map<String, Value>) -> bool) -> Decision {
    let Received {
        reply,
        requested_protocol,
        required,
        payload,
    } = received;
    if requested_protocol != LOCAL_PROTOCOL_VERSION {
        let refusal = WireRefusal::protocol(requested_protocol);
        return Decision::Refuse { reply, refusal };
    }
    let missing: Vec<Capability> = required.into_iter().filter(|c| !supported(c)).collect();
    if !missing.is_empty() {
        let refusal = WireRefusal::missing(requested_protocol, missing);
        return Decision::Refuse { reply, refusal };
    }
    if !accepts(&payload) {
        return Decision::Invalid("invalid request".into());
    }
    Decision::Answer { reply, payload }
}

/// Why a responder could not start.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StartError {
    #[error(transparent)]
    Machine(#[from] instrukt_core::machine::MachineError),
    #[error("the {worker} thread could not start: {source}")]
    Thread {
        worker: &'static str,
        source: std::io::Error,
    },
}

/// One kind's responder thread in the long-lived runner. The cluster
/// endpoint is retried inside the thread after a growing delay, and its
/// failure is recorded, where its host says, while it lasts.
pub(crate) struct Responder {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Responder {
    pub(crate) fn start(
        home: &Home,
        spec: ResponderSpec,
        fleet: &Fleet,
        mut answering: impl Answering,
        mut recorder: impl FailureRecorder,
    ) -> Result<Self, StartError> {
        let computer = machine::machine_id(home)?;
        let fleet = fleet.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let ResponderSpec { kind, worker } = spec;
        let handle = std::thread::Builder::new()
            .name(worker.into())
            .spawn(move || {
                // The cluster endpoint this worker polls, its queue made sure
                // of, opened again after a store failure.
                let mut open: Option<NatsClient> = None;
                let mut failing: Option<String> = None;
                // An earlier process's record is cleared by this worker's first
                // success; a later failure records again.
                let mut shown_healthy = false;
                let mut delay = Duration::from_secs(1);
                while !stopping.load(Ordering::Relaxed) {
                    match poll(kind, &fleet, &computer, &mut open, &mut answering) {
                        Ok(()) => {
                            if let Some(cause) = failing.take() {
                                tracing::info!(event = "fleet_responder_recovered", worker, cause = %cause);
                            }
                            if !shown_healthy {
                                shown_healthy = recorder.record(None);
                            }
                            delay = Duration::from_secs(1);
                        }
                        Err(PollError::Off) => break,
                        Err(PollError::Transport(error)) => {
                            open = None;
                            let cause = error.to_string();
                            shown_healthy = false;
                            if failing.as_deref() != Some(cause.as_str()) {
                                tracing::warn!(event = "fleet_responder_failing", worker, error = %error);
                                if recorder.record(Some(&cause)) {
                                    failing = Some(cause);
                                }
                            }
                            if !stopping.load(Ordering::Relaxed) {
                                std::thread::park_timeout(delay);
                            }
                            delay = (delay * 2).min(Duration::from_secs(60));
                        }
                        Err(PollError::Invalid(reason)) => {
                            tracing::error!(event = "fleet_request_unanswered", worker, %reason);
                        }
                    }
                }
                // A worker that ends leaves no record of an earlier failure.
                recorder.record(None);
            })
            .map_err(|source| StartError::Thread { worker, source })?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }

    /// Whether the responder's thread has ended: its kind switched off here,
    /// or unwound.
    pub(crate) fn ended(&self) -> bool {
        self.handle
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
    }
}

/// One poll: the kind's other work, then a short wait for a request,
/// answered when it comes. The queue is made sure of on the first poll and
/// after each store failure.
fn poll(
    kind: Kind,
    fleet: &Fleet,
    computer: &MachineId,
    open: &mut Option<NatsClient>,
    answering: &mut impl Answering,
) -> Result<(), PollError> {
    if !answering.enabled().map_err(PollError::Invalid)? {
        return Err(PollError::Off);
    }
    if open.is_none() {
        let cluster = fleet.cluster()?;
        waiting(&cluster, kind, computer)?;
        *open = Some(cluster);
    }
    let Some(cluster) = open.as_ref() else {
        return Ok(());
    };
    answering.tend(cluster)?;
    for request in take(cluster, kind, computer, 1, Some(POLL_WAIT))? {
        answer_request(kind, cluster, answering, &request)?;
    }
    Ok(())
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = &self.handle {
            handle.thread().unpark();
        }
        if let Some(handle) = self.handle.take()
            && let Err(error) = handle.join()
        {
            tracing::error!(event = "fleet_responder_panicked", error = ?error);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use serde_json::{Value, json};

    use super::super::_compatibility::{
        CAPABILITY_REFUSED, Capability, PROTOCOL_REFUSED, RefusalKind, WireRefusal,
    };
    use super::super::_query::EVALUATION;
    use super::{Decision, NotReceived, decide, receive};

    const PLACE: &str = "instrukt.fleet.eval.reply.0123456789abcdef0123456789abcdef";
    const NOW: i64 = 1_900_000_000;

    /// A structured request at `protocol` requiring `required`, expiring at
    /// `expires`, sent to `reply`.
    fn structured(reply: &str, protocol: u32, required: &[&str], expires: i64) -> Vec<u8> {
        serde_json::to_vec(&json!({"instrukt_fleet_envelope": {
            "reply": reply, "expires": expires, "protocol_version": protocol,
            "required_capabilities": required, "payload": {"format": 1}
        }}))
        .unwrap()
    }

    /// What is decided for `body`, and whether the kind's own payload check
    /// ran for it.
    fn decided(body: &[u8]) -> (Decision, bool) {
        let checked = Cell::new(false);
        let received = receive(EVALUATION, body, NOW).unwrap();
        let decision = decide(received, |_| {
            checked.set(true);
            true
        });
        (decision, checked.get())
    }

    #[test]
    fn a_flat_request_with_unfamiliar_fields_is_answered_on_the_baseline_protocol() {
        let body = json!({"reply": PLACE, "expires": NOW + 60, "format": 1, "later": [1]});
        let (decision, _) = decided(&serde_json::to_vec(&body).unwrap());
        let Decision::Answer { reply, payload } = decision else {
            panic!("not answered: {decision:?}");
        };
        assert_eq!(reply, PLACE);
        assert_eq!(Value::Object(payload), json!({"format": 1, "later": [1]}));
    }

    #[test]
    fn a_structured_request_this_build_honours_is_answered_with_its_inner_payload() {
        let body = structured(PLACE, 1, &["fleet.query.negotiation"], NOW + 60);
        let (decision, _) = decided(&body);
        let Decision::Answer { payload, .. } = decision else {
            panic!("not answered: {decision:?}");
        };
        assert_eq!(Value::Object(payload), json!({"format": 1}));
    }

    #[test]
    fn a_request_on_another_protocol_is_refused_without_checking_its_payload() {
        let (decision, checked) = decided(&structured(PLACE, 2, &[], NOW + 60));
        let Decision::Refuse { reply, refusal } = decision else {
            panic!("not refused: {decision:?}");
        };
        assert!(!checked);
        assert_eq!(reply, PLACE);
        assert_eq!(refusal.kind, RefusalKind::ProtocolIncompatible);
        assert_eq!(refusal.responder_protocol_version, 1);
        assert_eq!(refusal.requested_protocol_version, Some(2));
        assert_eq!(refusal.diagnostic, PROTOCOL_REFUSED);
    }

    #[test]
    fn a_request_requiring_an_unsupported_capability_is_refused_naming_exactly_it() {
        let body = structured(
            PLACE,
            1,
            &["fleet.membership.metadata", "fleet.later.lock"],
            NOW + 60,
        );
        let (decision, checked) = decided(&body);
        let Decision::Refuse { refusal, .. } = decision else {
            panic!("not refused: {decision:?}");
        };
        assert!(!checked);
        assert_eq!(
            refusal,
            WireRefusal {
                missing_capabilities: vec![Capability::parse("fleet.later.lock").unwrap()],
                ..WireRefusal::missing(1, Vec::new())
            }
        );
        assert_eq!(refusal.diagnostic, CAPABILITY_REFUSED);
    }

    #[test]
    fn an_expired_structured_request_is_left_unanswered() {
        assert_eq!(
            receive(EVALUATION, &structured(PLACE, 2, &[], NOW - 1), NOW),
            Err(NotReceived::Expired)
        );
    }

    #[test]
    fn a_structured_request_naming_a_foreign_reply_place_is_invalid() {
        let body = structured("instrukt.fleet.history.reply.0123", 2, &[], NOW + 60);
        assert!(matches!(
            receive(EVALUATION, &body, NOW),
            Err(NotReceived::Invalid(_))
        ));
    }

    #[test]
    fn a_malformed_structured_envelope_is_invalid() {
        let body = json!({"instrukt_fleet_envelope": {
            "reply": PLACE, "expires": NOW + 60, "protocol_version": "two",
            "required_capabilities": [], "payload": {}
        }});
        assert!(matches!(
            receive(EVALUATION, &serde_json::to_vec(&body).unwrap(), NOW),
            Err(NotReceived::Invalid(_))
        ));
    }
}
