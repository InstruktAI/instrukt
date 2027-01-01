//! The webhook intake queue `INSTRUKT_INBOUND`
//! (`project/instrukt/spec/feature/runner/event-transport`): deliveries the
//! ingress stored unread and the reacting computer has not settled yet. What it
//! holds is unverified and can carry a credential, so nothing here logs or
//! shows an entry's headers or body.

use std::fmt;
use std::time::Duration;

use async_nats::HeaderMap;
use async_nats::jetstream::{consumer, stream};
use instrukt_core::config::{Configuration, WebhookHome, webhook_domain};
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::MachineId;
use serde::{Deserialize, Serialize};

use crate::events::{EventHome, EventHomeOwner};
use crate::transport::{EventScope, EventTransport, NatsClient, NatsError, TransportError};

pub(super) const STREAM: &str = "INSTRUKT_INBOUND";
const SUBJECT: &str = "instrukt.inbound.deliveries";

/// The queue's one reader. It carries no computer's name: a work queue admits a
/// single reader, and another reacting computer goes on where this one stopped.
pub(super) const READER: &str = "webhook-intake";

/// The largest entry, its address and headers included: what a NATS server
/// accepts as one message unless it is set otherwise.
pub(super) const MAX_ENTRY_BYTES: usize = 1024 * 1024;
/// The most entries held; further ones are refused.
const MAX_ENTRIES: i64 = 10_000;
/// The most bytes held: a quarter of the file store of the server instrukt
/// places, so that events keep the larger part.
const MAX_BYTES: i64 = 256 * 1024 * 1024;
/// How long an entry waits for the reacting computer.
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How long a reader may hold an entry before it is offered again. A batch can
/// wait a minute for the state database's writer lock.
const ACK_WAIT: Duration = Duration::from_secs(120);

/// The kind of home an address names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum HomeKind {
    Project,
    Company,
}

impl HomeKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            HomeKind::Project => "project",
            HomeKind::Company => "company",
        }
    }
}

/// Where a delivery is addressed: `<kind>/<slug>/<domain>`. That it has this
/// form says nothing about whether the home or the source exists.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Address {
    pub(super) kind: HomeKind,
    pub(super) slug: ProjectSlug,
    pub(super) domain: String,
}

impl Address {
    /// The address in the request target `/hooks/inbound/<address>`, with
    /// nothing after it.
    pub(super) fn of_url(url: &str) -> Option<Self> {
        Self::parse(url.strip_prefix("/hooks/inbound/")?)
    }

    fn parse(text: &str) -> Option<Self> {
        let (kind, rest) = text.split_once('/')?;
        let kind = match kind {
            "project" => HomeKind::Project,
            "company" => HomeKind::Company,
            _ => return None,
        };
        let (slug, domain) = rest.split_once('/')?;
        if !webhook_domain(domain) {
            return None;
        }
        Some(Self {
            kind,
            slug: ProjectSlug::parse(slug).ok()?,
            domain: domain.to_owned(),
        })
    }

    pub(super) fn webhook_home(&self) -> WebhookHome {
        match self.kind {
            HomeKind::Project => WebhookHome::Project(self.slug.clone()),
            HomeKind::Company => WebhookHome::Company(self.slug.clone()),
        }
    }

    pub(super) fn origin(&self) -> EventHome {
        match self.kind {
            HomeKind::Project => EventHome::Project(self.slug.clone()),
            HomeKind::Company => EventHome::Company(self.slug.clone()),
        }
    }

    pub(super) fn owner(&self) -> EventHomeOwner {
        match self.kind {
            HomeKind::Project => EventHomeOwner::Unresolved,
            HomeKind::Company => EventHomeOwner::None,
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.kind.as_str(), self.slug, self.domain)
    }
}

/// One stored delivery: a line of JSON with its address and header lines, then
/// the exact bytes of its body. The sender's headers stay inside the entry, so
/// none of them is ever read by the NATS server.
pub(super) struct Delivery<'a> {
    pub(super) address: Address,
    headers: Vec<(String, String)>,
    pub(super) body: &'a [u8],
}

#[derive(Serialize, Deserialize)]
struct Head {
    address: String,
    headers: Vec<(String, String)>,
}

impl<'a> Delivery<'a> {
    pub(super) fn decode(entry: &'a [u8]) -> Option<Self> {
        let end = entry.iter().position(|byte| *byte == b'\n')?;
        let head: Head = serde_json::from_slice(&entry[..end]).ok()?;
        Some(Self {
            address: Address::parse(&head.address)?,
            headers: head.headers,
            body: &entry[end + 1..],
        })
    }

    /// The header `name`, unless it is missing or repeated.
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        let mut values = self
            .headers
            .iter()
            .filter(|(sent, _)| sent.eq_ignore_ascii_case(name));
        let (_, value) = values.next()?;
        values.next().is_none().then_some(value)
    }
}

/// An entry's line before its body.
pub(super) fn entry_head<'h>(
    address: &Address,
    headers: impl Iterator<Item = (&'h str, &'h str)>,
) -> Result<Vec<u8>, serde_json::Error> {
    let mut head = serde_json::to_vec(&Head {
        address: address.to_string(),
        headers: headers
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
    })?;
    head.push(b'\n');
    Ok(head)
}

/// Makes sure the queue is on the cluster scope's endpoint, and returns that
/// endpoint's client.
pub(super) fn prepare(transport: &EventTransport) -> Result<NatsClient, TransportError> {
    let client = transport.endpoint(EventScope::Cluster)?;
    client.ensure_stream(stream::Config {
        name: STREAM.into(),
        subjects: vec![SUBJECT.into()],
        retention: stream::RetentionPolicy::WorkQueue,
        discard: stream::DiscardPolicy::New,
        storage: stream::StorageType::File,
        max_messages: MAX_ENTRIES,
        max_bytes: MAX_BYTES,
        max_age: MAX_AGE,
        max_message_size: i32::try_from(MAX_ENTRY_BYTES).unwrap_or(i32::MAX),
        ..Default::default()
    })?;
    Ok(client)
}

/// Makes sure the queue and its reader are there.
pub(super) fn prepare_reader(transport: &EventTransport) -> Result<NatsClient, TransportError> {
    let client = prepare(transport)?;
    client.ensure_consumer(
        STREAM,
        consumer::pull::Config {
            durable_name: Some(READER.into()),
            deliver_policy: consumer::DeliverPolicy::All,
            ack_policy: consumer::AckPolicy::Explicit,
            ack_wait: ACK_WAIT,
            // An entry is offered until it is settled.
            max_deliver: -1,
            // Entries waiting for a repair count as pending. With room for all
            // of them, they never keep another home's from being offered.
            max_ack_pending: MAX_ENTRIES,
            ..Default::default()
        },
    )?;
    Ok(client)
}

/// Whether this computer, `computer`, uses the queue as `config` places it, and
/// then whether it reads it.
fn placement(config: &Configuration, computer: &MachineId) -> Option<bool> {
    let ingress = config.agreed_ingress()?;
    let reads = ingress.reacting == *computer;
    let stores = ingress.computer == *computer;
    (reads || stores).then_some(reads)
}

fn too_small(accepts: usize) -> String {
    format!(
        "the cluster endpoint accepts messages of {accepts} bytes, and a stored webhook delivery can take {MAX_ENTRY_BYTES}; raise `max_payload` on that NATS server"
    )
}

/// Places what this computer needs of the queue, before any delivery arrives.
pub(crate) fn install(config: &Configuration, computer: &MachineId) -> anyhow::Result<()> {
    let Some(reads) = placement(config, computer) else {
        return Ok(());
    };
    let transport = EventTransport::from_config(config)?;
    let client = if reads {
        prepare_reader(&transport)?
    } else {
        prepare(&transport)?
    };
    let accepts = client.max_payload();
    anyhow::ensure!(accepts >= MAX_ENTRY_BYTES, too_small(accepts));
    Ok(())
}

/// What this computer needs of the queue and does not find. An endpoint that
/// cannot be reached is reported by the event readers on it.
pub(crate) fn missing(
    config: &Configuration,
    computer: &MachineId,
    transport: &EventTransport,
) -> Result<Vec<String>, TransportError> {
    let Some(reads) = placement(config, computer) else {
        return Ok(Vec::new());
    };
    let Ok(client) = transport.endpoint(EventScope::Cluster) else {
        return Ok(Vec::new());
    };
    let mut missing = Vec::new();
    if client.stream_info(STREAM)?.is_none() {
        missing.push(format!(
            "the cluster endpoint lacks the stream {STREAM}; run instrukt install"
        ));
    } else if reads && client.consumer_info(STREAM, READER)?.is_none() {
        missing.push(format!(
            "the cluster endpoint lacks the reader {READER}; run instrukt install"
        ));
    }
    let accepts = client.max_payload();
    if accepts < MAX_ENTRY_BYTES {
        missing.push(too_small(accepts));
    }
    Ok(missing)
}

/// Appends `entry`; once this returns, the queue holds it.
pub(super) fn store(client: &NatsClient, entry: Vec<u8>) -> Result<(), NatsError> {
    let accepted = client.publish(SUBJECT, HeaderMap::new(), entry)?;
    if accepted.stream == STREAM {
        Ok(())
    } else {
        Err(NatsError::Failed {
            what: "webhook intake",
            detail: format!("stored on `{}` instead of `{STREAM}`", accepted.stream),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Address, Delivery, entry_head};

    #[test]
    fn an_address_ends_at_its_domain() {
        assert!(Address::of_url("/hooks/inbound/project/fork/erp").is_some());
        assert!(Address::of_url("/hooks/inbound/project/fork/erp/extra").is_none());
        assert!(Address::of_url("/hooks/inbound/project/fork/erp?key=value").is_none());
    }

    #[test]
    fn an_address_names_a_project_or_a_company() {
        assert!(Address::of_url("/hooks/inbound/company/acme/erp").is_some());
        assert!(Address::of_url("/hooks/inbound/person/fork/erp").is_none());
    }

    #[test]
    fn a_body_with_line_breaks_and_any_bytes_survives_its_entry() {
        let address = Address::of_url("/hooks/inbound/company/acme/erp").unwrap();
        let body = b"\n\xff{\"a\":\n1}\n";
        let mut entry = entry_head(&address, [("X-One", "a\tb")].into_iter()).unwrap();
        entry.extend_from_slice(body);
        let delivery = Delivery::decode(&entry).unwrap();
        assert_eq!(delivery.address, address);
        assert_eq!(delivery.header("x-one"), Some("a\tb"));
        assert_eq!(delivery.body, body);
    }

    #[test]
    fn a_repeated_header_counts_as_missing() {
        let address = Address::of_url("/hooks/inbound/company/acme/erp").unwrap();
        let entry = entry_head(&address, [("X-Sig", "a"), ("x-sig", "b")].into_iter()).unwrap();
        assert_eq!(Delivery::decode(&entry).unwrap().header("X-Sig"), None);
    }
}
