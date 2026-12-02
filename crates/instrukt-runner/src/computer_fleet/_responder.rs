//! The answering half of the fleet query: a responder thread per query kind
//! in the long-lived runner, and the one answer path every answering place
//! shares.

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

use super::_failure::FailureRecorder;
use super::_query::{Envelope, Fleet, Kind, settle, take, waiting};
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
/// not of the kind's form is left unanswered. Every request but one this
/// computer no longer answers leaves the queue once handled.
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

/// The answer written for `body`: `Ok(true)` when it was answered, `Ok(false)`
/// when it had expired.
fn respond(
    kind: Kind,
    cluster: &NatsClient,
    answering: &impl Answering,
    body: &[u8],
) -> Result<bool, PollError> {
    let request: Envelope<Map<String, Value>> = serde_json::from_slice(body)
        .map_err(|error| PollError::Invalid(format!("unreadable request: {error}")))?;
    if request.expires < jiff::Timestamp::now().as_second() {
        return Ok(false);
    }
    if !kind.is_reply_place(&request.reply) || !answering.accepts(&request.payload) {
        return Err(PollError::Invalid("invalid request".into()));
    }
    if !answering.enabled().map_err(PollError::Invalid)? {
        return Err(PollError::Off);
    }
    let answer = answering
        .answer(request.payload)
        .map_err(|error| PollError::Invalid(format!("unencodable answer: {error}")))?;
    cluster.send(&request.reply, answer.into_bytes())?;
    Ok(true)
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
