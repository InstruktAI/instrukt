//! The reacting computer's side of the webhook intake queue: it takes each
//! stored delivery, verifies it against the home its address names and
//! publishes its event, refuses it, or leaves it for later
//! (`project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_nats::jetstream::{self, AckKind};
use instrukt_core::config::{
    AgreedIngress, ConfigError, Configuration, SecretSource, SigningSecrets, WebhookHome,
    WebhookProtocol, WebhookSource,
};
use instrukt_core::event_type::DeliveryKind;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::publication::PublishedRecord;
use jiff::Timestamp;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::_protocol;
use super::_queue::{self, Address, Delivery, HomeKind};
use super::_refusals::{self, Refusal, Refused};
use crate::events::{EnvelopeError, EventEnvelope, EventRef, ReferenceKind, occurrence_id};
use crate::state::RunnerState;
use crate::transport::{EventScope, EventTransport, NatsError, TransportError, nats};

/// Deliveries read from the queue at a time.
const BATCH: usize = 20;
/// How long one pass goes on before it returns; it ends with its batch.
const PASS_TIME: Duration = Duration::from_secs(10);
/// How long a read waits for a delivery when none has to arrive: the answer to
/// whether any is there.
const AT_ONCE: Duration = Duration::from_millis(200);
/// The longest time until a delivery that could not be judged is offered again:
/// long enough for a whole queue of them to pass between two offers, so that
/// they never use up the passes other homes' deliveries need.
const LONGEST_RETRY: Duration = Duration::from_secs(300);

/// When a delivery that could not be judged is offered again, `offered` times
/// offered so far.
fn retry_after(offered: i64) -> Duration {
    let doublings = u32::try_from(offered.clamp(1, 16) - 1).unwrap_or(0);
    Duration::from_secs(1 << doublings).min(LONGEST_RETRY)
}

/// What a pass found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// Another computer takes the deliveries, or none does.
    NotReacting,
    Done,
}

enum Verdict {
    Published,
    Refused(Refusal),
    /// It cannot be judged or published now, for this cause.
    Kept(String),
}

/// The queue's reader on this computer, `computer`.
pub struct WebhookIntake {
    state: RunnerState,
    transport: Arc<EventTransport>,
    computer: String,
}

impl WebhookIntake {
    pub fn new(state: RunnerState, transport: Arc<EventTransport>, computer: &str) -> Self {
        Self {
            state,
            transport,
            computer: computer.into(),
        }
    }

    /// Takes what the queue offers, for a bounded time, while this is the
    /// reacting computer. The first read waits `patience` for a delivery.
    pub fn pass(&self, patience: Option<Duration>) -> Result<Pass, TransportError> {
        // Read for each pass, so a change of the reacting computer takes hold.
        let Some(ingress) = Configuration::load_global(self.home())?
            .agreed_ingress()
            .filter(|ingress| ingress.reacting.as_str() == self.computer)
        else {
            return Ok(Pass::NotReacting);
        };
        let client = _queue::prepare_reader(&self.transport)?;
        let until = Instant::now() + patience.unwrap_or_default() + PASS_TIME;
        let first = client.fetch(
            _queue::STREAM,
            _queue::READER,
            1,
            Some(patience.unwrap_or(AT_ONCE)),
        )?;
        if first.is_empty() {
            return Ok(Pass::Done);
        }
        self.transport.prepare(EventScope::Cluster)?;
        let mut unjudged = BTreeSet::new();
        let mut batch = first;
        while !batch.is_empty() {
            self.settle(&ingress, batch, &mut unjudged)?;
            if Instant::now() >= until {
                break;
            }
            batch = client.fetch(_queue::STREAM, _queue::READER, BATCH, Some(AT_ONCE))?;
        }
        Ok(Pass::Done)
    }

    /// Judges the deliveries of `batch`. Each is settled after its event or its
    /// refusal is stored, or handed back. A source in `unjudged` could not be
    /// read in this pass and is not asked again.
    fn settle(
        &self,
        ingress: &AgreedIngress,
        batch: Vec<jetstream::Message>,
        unjudged: &mut BTreeSet<Address>,
    ) -> Result<(), TransportError> {
        let mut refused = Vec::new();
        let mut handled = Vec::new();
        for message in batch {
            let (stored, offered) = offer(&message)?;
            let Some(delivery) = Delivery::decode(&message.payload) else {
                tracing::error!(event = "webhook_entry_unreadable");
                handled.push(message);
                continue;
            };
            let kept = || nats::acknowledge(&message, AckKind::Nak(Some(retry_after(offered))));
            if unjudged.contains(&delivery.address) {
                kept()?;
                continue;
            }
            match self.judge(ingress, &delivery, stored)? {
                Verdict::Published => handled.push(message),
                Verdict::Refused(reason) => {
                    refused.push(Refused {
                        address: delivery.address.to_string(),
                        reason,
                        at: stored,
                    });
                    handled.push(message);
                }
                Verdict::Kept(cause) => {
                    tracing::warn!(event = "webhook_kept", address = %delivery.address, %cause);
                    kept()?;
                    unjudged.insert(delivery.address);
                }
            }
        }
        if !refused.is_empty() {
            _refusals::record(&self.state, &refused)?;
            tracing::warn!(event = "webhooks_refused", count = refused.len());
        }
        for message in &handled {
            nats::acknowledge(message, AckKind::Ack)?;
        }
        Ok(())
    }

    fn home(&self) -> &Home {
        self.state.home()
    }

    /// Verifies one delivery and publishes its event. An error means the event
    /// stream did not take it, which concerns every delivery.
    fn judge(
        &self,
        ingress: &AgreedIngress,
        delivery: &Delivery<'_>,
        stored: Timestamp,
    ) -> Result<Verdict, TransportError> {
        let source = match DeclaredSource::read(self.home(), ingress, &delivery.address) {
            Ok(source) => source,
            Err(verdict) => return Ok(verdict),
        };
        if let Err(verdict) = source.authenticate(self.home(), delivery) {
            return Ok(verdict);
        }
        let Ok((event, claim)) = source.event(ingress, delivery, stored) else {
            return Ok(Verdict::Refused(Refusal::Malformed));
        };
        Ok(match self.transport.publish_claimed(&event, &claim)? {
            Some(_) => Verdict::Published,
            None => Verdict::Refused(Refusal::TooLarge),
        })
    }
}

/// When the queue stored `message`, and how often it was offered.
fn offer(message: &jetstream::Message) -> Result<(Timestamp, i64), NatsError> {
    let unreadable = |error: String| NatsError::Failed {
        what: "webhook intake",
        detail: error,
    };
    let info = message
        .info()
        .map_err(|error| unreadable(error.to_string()))?;
    let stored = Timestamp::from_nanosecond(info.published.unix_timestamp_nanos())
        .map_err(|error| unreadable(error.to_string()))?;
    Ok((stored, info.delivered))
}

/// The longest name a home's files can carry; a longer one names no home.
const MAX_HOME_NAME: usize = 200;

/// The declaring home of an address, as read for one delivery.
struct Declaring {
    /// The configuration holding the home's `webhooks:` declarations.
    sources: Configuration,
    secrets: SecretSource,
}

impl Declaring {
    /// The home of `kind` named `name`, from its files as they are now: a runner's
    /// admitted configuration may be older than the declaration a delivery
    /// was sent for. Refused where there is none, kept where there is one that
    /// cannot be read.
    fn read(home: &Home, kind: HomeKind, name: &ProjectSlug) -> Result<Self, Verdict> {
        let kept = |error: &dyn std::fmt::Display| {
            Verdict::Kept(format!("cannot read webhook configuration: {error}"))
        };
        let unknown = || Verdict::Refused(Refusal::UnknownHome);
        if name.as_str().len() > MAX_HOME_NAME {
            return Err(unknown());
        }
        match kind {
            HomeKind::Project => {
                let checkout = PublishedRecord::load(home, name)
                    .map_err(|error| kept(&error))?
                    .ok_or_else(unknown)?
                    .checkout;
                let sources = Configuration::load_from_files(home, Some(&checkout))
                    .map_err(|error| kept(&error))?;
                let declared = sources.project().map_err(|error| kept(&error))?;
                if declared.as_ref() != Some(name) {
                    return Err(kept(&"the registered checkout does not name this project"));
                }
                Ok(Self {
                    sources,
                    secrets: SecretSource::Machine,
                })
            }
            HomeKind::Company => {
                let sources = Configuration::load_company_from_file(home, name).map_err(
                    |error| match error {
                        ConfigError::NoLayer { .. } => unknown(),
                        error => kept(&error),
                    },
                )?;
                Ok(Self {
                    sources,
                    secrets: SecretSource::Company(name.clone()),
                })
            }
        }
    }
}

/// The source an address names, with what verifies its deliveries.
struct DeclaredSource {
    declaring: Declaring,
    source: WebhookSource,
    protocol: WebhookProtocol,
    secrets: SigningSecrets,
}

impl DeclaredSource {
    fn read(home: &Home, ingress: &AgreedIngress, address: &Address) -> Result<Self, Verdict> {
        let declaring = Declaring::read(home, address.kind, &address.slug)?;
        let source = declaring
            .sources
            .webhooks()
            .map_err(|error| Verdict::Kept(error.to_string()))?
            .remove(&address.domain)
            .ok_or(Verdict::Refused(Refusal::UndeclaredSource))?;
        let protocol = source
            .protocol()
            .map_err(|error| Verdict::Kept(error.to_string()))?;
        let secrets = source
            .resolve_admitted(home, ingress, &declaring.secrets)
            .map_err(|error| Verdict::Kept(error.to_string()))?;
        Ok(Self {
            declaring,
            source,
            protocol,
            secrets,
        })
    }

    /// Checks who sent `delivery`, over the exact bytes received.
    fn authenticate(&self, home: &Home, delivery: &Delivery<'_>) -> Result<(), Verdict> {
        let Some(header) = self.source.signature_header() else {
            if !_protocol::verify_bearer(delivery.header("Authorization"), &self.secrets) {
                return Err(Verdict::Refused(Refusal::Unauthenticated));
            }
            let sources = self
                .declaring
                .sources
                .webhooks()
                .map_err(|error| Verdict::Kept(error.to_string()))?;
            return self
                .source
                .check_bearer_uniqueness(
                    home,
                    Some(&delivery.address.webhook_home()),
                    &delivery.address.domain,
                    &self.secrets,
                    Some((&sources, &self.declaring.secrets)),
                )
                .map_err(|error| Verdict::Kept(error.to_string()));
        };
        let signature = delivery.header(header);
        if _protocol::verify(delivery.body, signature, &self.secrets, self.protocol) {
            Ok(())
        } else {
            Err(Verdict::Refused(Refusal::Unauthenticated))
        }
    }

    /// The event of a verified `delivery` and the claim it is published under.
    fn event(
        &self,
        ingress: &AgreedIngress,
        delivery: &Delivery<'_>,
        stored: Timestamp,
    ) -> Result<(EventEnvelope, String), EnvelopeError> {
        let address = &delivery.address;
        let (name, data) = _protocol::decode(
            &self.source,
            delivery.body,
            delivery.header("Content-Type"),
            delivery.header("X-GitHub-Event"),
        )
        .map_err(|()| EnvelopeError::Declaration("body does not fit its declaration".into()))?;
        let provider_id = delivery
            .header("X-GitHub-Delivery")
            .filter(|id| self.protocol == WebhookProtocol::Github && !id.trim().is_empty());
        let identity = match provider_id {
            Some(id) => id.to_owned(),
            None => hex::encode(Sha256::digest(delivery.body)),
        };
        let claim = occurrence_id(&[
            &address.domain,
            self.protocol.as_str(),
            address.kind.as_str(),
            address.slug.as_str(),
            &identity,
            "0",
        ]);
        let source = format!(
            "{}:{}:{}",
            address.domain,
            address.kind.as_str(),
            address.slug
        );
        let subject = match self.source.subject_from() {
            Some(field) => format!(
                "{source}/{}",
                crate::keyed::encode(&subject_value(&data, field)?)
            ),
            None => source,
        };
        let mut extensions =
            BTreeMap::from([("inbound_verify".into(), self.protocol.as_str().into())]);
        if self.source.delivery_kind(&name) == DeliveryKind::State {
            extensions.insert("inbound_delivery".into(), "state".into());
        }
        let event = EventEnvelope {
            id: claim.clone(),
            event_type: format!("{}.{name}", address.domain),
            source: ingress.computer.as_str().into(),
            subject: EventRef::new(ReferenceKind::InboundSource, &subject)?,
            time: stored.try_into()?,
            data,
            home: address.origin(),
            home_owner: address.owner(),
            related: Vec::new(),
            causationid: None,
            extensions,
        };
        event.encode()?;
        Ok((event, claim))
    }
}

/// The nonempty string or number at the dotted `field` of `data`.
fn subject_value(
    data: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<String, EnvelopeError> {
    let mut components = field.split('.');
    let mut found = components.next().and_then(|first| data.get(first));
    for component in components {
        found = found.and_then(|value| value.get(component));
    }
    match found {
        Some(Value::String(text)) if !text.is_empty() => Ok(text.clone()),
        Some(Value::Number(number)) => Ok(number.to_string()),
        _ => Err(EnvelopeError::Declaration(format!(
            "subject field {field} must be a nonempty string or number"
        ))),
    }
}

/// A declared source, or a home that may declare one, whose deliveries wait.
pub(crate) struct Unready {
    /// `project <slug>` or `company <name>`.
    pub(crate) home: String,
    /// The source, or `None` when the home itself cannot be read.
    pub(crate) domain: Option<String>,
    pub(crate) cause: String,
}

/// What keeps deliveries waiting on this computer, from the homes' files as
/// they are now. A cause names homes and references, never a value.
pub(crate) fn unready(home: &Home, ingress: &AgreedIngress) -> Vec<Unready> {
    let projects = PublishedRecord::load_all(home)
        .unwrap_or_default()
        .into_iter()
        .map(|record| (HomeKind::Project, record.project));
    let companies = instrukt_core::config::company_folders(home)
        .unwrap_or_default()
        .into_iter()
        .map(|(name, _)| (HomeKind::Company, name));
    let mut unready = Vec::new();
    for (kind, name) in projects.chain(companies) {
        let label = format!("{} {name}", kind.as_str());
        let declaring = match Declaring::read(home, kind, &name) {
            Ok(declaring) => declaring,
            Err(Verdict::Kept(cause)) => {
                unready.push(Unready {
                    home: label,
                    domain: None,
                    cause,
                });
                continue;
            }
            Err(_) => continue,
        };
        let sources = match declaring.sources.webhooks() {
            Ok(sources) => sources,
            Err(error) => {
                unready.push(Unready {
                    home: label,
                    domain: None,
                    cause: error.to_string(),
                });
                continue;
            }
        };
        let webhook_home = match kind {
            HomeKind::Project => WebhookHome::Project(name.clone()),
            HomeKind::Company => WebhookHome::Company(name.clone()),
        };
        for (domain, source) in &sources {
            if let Err(error) = source.admit(
                home,
                ingress,
                Some(&webhook_home),
                domain,
                &declaring.secrets,
                Some((&sources, &declaring.secrets)),
            ) {
                unready.push(Unready {
                    home: label.clone(),
                    domain: Some(domain.clone()),
                    cause: error.to_string(),
                });
            }
        }
    }
    unready
}

/// What `instrukt events status` shows of the deliveries on the reacting
/// computer: how many wait and for how long, what keeps them waiting, and what
/// was refused.
pub(crate) fn status(
    home: &Home,
    config: &Configuration,
    ingress: &AgreedIngress,
    now: Timestamp,
) -> Result<Value, crate::state::StateError> {
    let queue = EventTransport::from_config(config)
        .and_then(|transport| transport.endpoint(EventScope::Cluster))
        .and_then(|client| Ok(client.stream_info(_queue::STREAM)?));
    let (waiting, oldest) = match queue {
        Ok(Some(info)) if info.state.messages > 0 => (
            json!(info.state.messages),
            Timestamp::from_nanosecond(info.state.first_timestamp.unix_timestamp_nanos()).ok(),
        ),
        Ok(_) => (json!(0), None),
        // Why the endpoint cannot be read stands among the findings.
        Err(_) => (Value::Null, None),
    };
    let cannot_verify: Vec<Value> = unready(home, ingress)
        .into_iter()
        .map(|found| json!({"home": found.home, "source": found.domain, "cause": found.cause}))
        .collect();
    let (refused, others) = match _refusals::read(&RunnerState::new(home)) {
        Ok((refused, others)) => (json!(refused), json!(others)),
        // The status says so of the database itself.
        Err(error) if error.of_another_version() => (Value::Null, Value::Null),
        Err(error) => return Err(error),
    };
    Ok(json!({
        "waiting": waiting,
        "oldest_waiting_since": oldest.map(|oldest| oldest.to_string()),
        "oldest_waited_seconds": oldest.map(|oldest| now.duration_since(oldest).as_secs().max(0)),
        "cannot_verify": cannot_verify,
        "refused": refused,
        "other_refusals": others,
    }))
}

#[cfg(test)]
mod tests {
    use super::{LONGEST_RETRY, retry_after};
    use std::time::Duration;

    #[test]
    fn a_waiting_delivery_is_offered_soon_at_first_and_never_rarely() {
        assert_eq!(retry_after(1), Duration::from_secs(1));
        assert_eq!(retry_after(4), Duration::from_secs(8));
        assert_eq!(retry_after(10_000), LONGEST_RETRY);
    }
}
