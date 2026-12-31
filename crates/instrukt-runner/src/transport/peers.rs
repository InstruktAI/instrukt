//! Questions one of a developer's computers asks another and waits for,
//! where the answer may have changed something there
//! (`project/instrukt/spec/feature/runner/build-computers`).
//!
//! Who asks whom stands in the subject, and the messaging server grants each
//! computer's key only the subjects that name it ([`rights`]). So the server
//! vouches for the asker and for the answerer, and a key without a grant,
//! such as a company environment's, neither reaches a computer nor hears of
//! one. Nothing is kept: a question reaches only a computer listening now,
//! and one without an answer in time is unconfirmed, not refused.

use std::time::{Duration, Instant};

use instrukt_core::machine::MachineId;
use ring::rand::{SecureRandom as _, SystemRandom};

use super::{NatsClient, NatsError};

const QUESTIONS: &str = "instrukt.peers.v1.ask";
const ANSWERS: &str = "instrukt.peers.v1.answer";
/// How long the server may take to pass on a message to its own sender.
const VOUCH_WAIT: Duration = Duration::from_secs(5);

/// The largest question or answer: what a NATS server takes in one message
/// by default.
pub const MAX_BODY: usize = 1024 * 1024;

/// What the messaging server grants one computer's key for this exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rights {
    pub publish: [String; 2],
    pub subscribe: [String; 2],
}

/// The subjects `computer` needs: to ask any computer and answer any, each
/// under its own name alone, and to hear what is addressed to it.
pub fn rights(computer: &MachineId) -> Rights {
    Rights {
        publish: [
            format!("{QUESTIONS}.*.{computer}.*"),
            format!("{ANSWERS}.*.{computer}.*"),
        ],
        subscribe: [
            format!("{QUESTIONS}.{computer}.*.*"),
            format!("{ANSWERS}.{computer}.*.*"),
        ],
    }
}

/// Why a question brought no answer.
#[derive(Debug, thiserror::Error)]
pub enum PeerError {
    /// The other computer may or may not have acted on it.
    #[error("no answer came in time; whether the other computer acted on it is unknown")]
    Unconfirmed,
    /// Nobody listened there: the question reached no one.
    #[error("the other computer is not listening")]
    Away,
    #[error("{what} of {bytes} bytes is larger than the {MAX_BODY} one message holds")]
    TooLarge { what: &'static str, bytes: usize },
    #[error("the messaging server lets a computer speak or listen under another one's name")]
    Unvouched,
    #[error("cannot name the question: the system's randomness is unavailable")]
    Randomness,
    #[error(transparent)]
    Transport(#[from] NatsError),
}

/// A question as it arrived. The messaging server vouches for `from`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub from: MachineId,
    pub body: Vec<u8>,
}

/// This computer among the developer's computers.
#[derive(Clone)]
pub struct Peers {
    client: NatsClient,
    computer: MachineId,
}

impl Peers {
    /// The exchange over `client`, connected to the shared messaging server
    /// with the key of `computer`, this one.
    pub fn new(client: NatsClient, computer: MachineId) -> Self {
        Self { client, computer }
    }

    /// Asks `other` and waits up to `patience` for its answer, no longer than
    /// it takes the server to say that nobody listens there.
    pub fn ask(
        &self,
        other: &MachineId,
        body: Vec<u8>,
        patience: Duration,
    ) -> Result<Vec<u8>, PeerError> {
        admit("a question", &body)?;
        let deadline = Instant::now() + patience;
        let name = fresh_name()?;
        let me = &self.computer;
        // Listening first: the server handles both in the order sent.
        let place = format!("{ANSWERS}.{me}.{other}.{name}");
        let mut answers = self.client.subscribe(&place)?;
        self.client
            .send_for_reply(&format!("{QUESTIONS}.{other}.{me}.{name}"), &place, body)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        let answer = self
            .client
            .receive(&mut answers, remaining)?
            .ok_or(PeerError::Unconfirmed)?;
        if answer.status == Some(async_nats::StatusCode::NO_RESPONDERS) {
            return Err(PeerError::Away);
        }
        Ok(answer.payload.into())
    }

    /// Whether the messaging server says truly who speaks: it lets this
    /// computer neither speak under another name nor hear what is meant for
    /// another one. Without that no answer and no question can be trusted.
    /// It says nothing of keys that may manage the server's streams, which
    /// can have the server itself pass on a message.
    pub fn vouched(&self) -> Result<bool, PeerError> {
        let me = &self.computer;
        let stranger = fresh_name()?;
        let name = fresh_name()?;
        let mut mine = self.client.subscribe(&format!("{ANSWERS}.{me}.*.{name}"))?;
        // None of these may bring anything: a question under another name,
        // and what is meant for another computer.
        let mut closed = [
            format!("{QUESTIONS}.{me}.{stranger}.{name}"),
            format!("{QUESTIONS}.{stranger}.*.{name}"),
            format!("{ANSWERS}.{stranger}.*.{name}"),
        ]
        .iter()
        .map(|subject| self.client.subscribe(subject))
        .collect::<Result<Vec<_>, _>>()?;
        // The server handles what one connection sends in its order: once
        // the last of these is here, so is every other one it let through.
        for subject in [
            format!("{QUESTIONS}.{me}.{stranger}.{name}"),
            format!("{QUESTIONS}.{stranger}.{me}.{name}"),
            format!("{ANSWERS}.{stranger}.{me}.{name}"),
            format!("{ANSWERS}.{me}.{stranger}.{name}"),
            format!("{ANSWERS}.{me}.{me}.{name}"),
        ] {
            self.client.send(&subject, Vec::new())?;
        }
        let first = self
            .client
            .receive(&mut mine, VOUCH_WAIT)?
            .ok_or(PeerError::Unconfirmed)?;
        let forged = !first
            .subject
            .as_str()
            .ends_with(&format!("{me}.{me}.{name}"));
        for subject in &mut closed {
            if self.client.receive(subject, Duration::ZERO)?.is_some() {
                return Ok(false);
            }
        }
        Ok(!forged)
    }

    /// Listens for questions to this computer.
    pub fn listen(&self) -> Result<Listener, PeerError> {
        let questions = self
            .client
            .subscribe(&format!("{QUESTIONS}.{}.*.*", self.computer))?;
        Ok(Listener {
            peers: self.clone(),
            questions,
        })
    }
}

/// Questions to this computer, answered one at a time.
pub struct Listener {
    peers: Peers,
    questions: async_nats::Subscriber,
}

impl Listener {
    /// Answers the next question that arrives within `patience`; whether one
    /// did. `None` for an answer, or one that cannot be sent, leaves the
    /// question unconfirmed for its asker.
    pub fn answer_next(
        &mut self,
        patience: Duration,
        answer: impl FnOnce(Question) -> Option<Vec<u8>>,
    ) -> Result<bool, PeerError> {
        let client = &self.peers.client;
        let Some(message) = client.receive(&mut self.questions, patience)? else {
            return Ok(false);
        };
        let mut place = message.subject.as_str().rsplit('.');
        let (Some(name), Some(from)) = (place.next(), place.next().and_then(MachineId::parse))
        else {
            tracing::warn!(event = "peer_question_unreadable", subject = %message.subject);
            return Ok(false);
        };
        let to = format!("{ANSWERS}.{from}.{}.{name}", self.peers.computer);
        let question = Question {
            from,
            body: message.payload.into(),
        };
        if let Some(answer) = answer(question) {
            admit("an answer", &answer)?;
            client.send(&to, answer)?;
        }
        Ok(true)
    }
}

fn admit(what: &'static str, body: &[u8]) -> Result<(), PeerError> {
    if body.len() > MAX_BODY {
        return Err(PeerError::TooLarge {
            what,
            bytes: body.len(),
        });
    }
    Ok(())
}

/// A name no other question has.
fn fresh_name() -> Result<String, PeerError> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| PeerError::Randomness)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
