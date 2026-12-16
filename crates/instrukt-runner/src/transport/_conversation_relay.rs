//! Cross-computer conversation intake relay over Core NATS with reciprocal
//! `nkeys::XKey` sealed-box envelopes (`@architecture#Handoff to a different computer`).
//!
//! Security and transport invariants:
//! - Uses exact versioned Core NATS subjects disjoint from every JetStream
//!   stream (`instrukt.relay.conversations.v1.{submit,reply}.*`).
//! - Never falls back to local NATS or plaintext `nats://` for a remote route.
//! - Subscribes and flushes the constrained fresh reply subject BEFORE sending.
//! - Verifies reciprocal XKey possession (`from_seed(seed).public_key() == pinned_pub`)
//!   before sealing or opening; never trusts keys offered by messages.
//! - Validates direction, version, route, ingress/destination computers,
//!   company, connector, canonical registration, constrained reply subject,
//!   correlation, and expiry on both sides; tolerates unknown optional fields.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use instrukt_core::config::ConversationRoute;
use jiff::{SignedDuration, Timestamp};
use nkeys::XKey;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::interfaces::AcceptedConversationSubmission;
use crate::transport::nats::{NatsClient, NatsError, message_id};
use crate::transport::{CONVERSATIONS_STREAM, CONVERSATIONS_SUBJECT};

/// Wire protocol version for cross-computer conversation relay envelopes.
pub const RELAY_PROTOCOL_VERSION: u8 = 1;

const DIRECTION_INGRESS_TO_DEST: &str = "ingress_to_destination";
const DIRECTION_DEST_TO_INGRESS: &str = "destination_to_ingress";

/// Maximum sealed envelope size accepted on relay subjects (512 KiB).
pub const MAX_RELAY_ENVELOPE_BYTES: usize = 512 * 1024;

/// Exact Core NATS submission subject for one remote destination route.
/// Disjoint from all JetStream streams (`INSTRUKT_LOCAL`, `INSTRUKT_EVENTS`,
/// `INSTRUKT_CONVERSATIONS`, `INSTRUKT_FLEET`, `INSTRUKT_ADVISORIES`).
pub fn relay_submit_subject(destination_computer: &str, route: &str) -> String {
    format!("instrukt.relay.conversations.v1.submit.{destination_computer}.{route}")
}

/// Reply subject prefix for one `(ingress_computer, route)` pair, used in
/// directional NATS ACLs (`<prefix>.*`).
pub fn relay_reply_prefix(ingress_computer: &str, route: &str) -> String {
    format!("instrukt.relay.conversations.v1.reply.{ingress_computer}.{route}")
}

/// Exact constrained reply subject for one correlation ID.
pub fn relay_reply_subject(ingress_computer: &str, route: &str, correlation: &str) -> String {
    format!(
        "{}.{correlation}",
        relay_reply_prefix(ingress_computer, route)
    )
}

/// Acknowledgement status returned inside the destination's sealed reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RelayAckStatus {
    Accepted,
    Rejected { reason: String },
    Unavailable { reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RelaySubmission {
    version: u8,
    direction: String,
    route: String,
    ingress_computer: String,
    destination_computer: String,
    company: String,
    connector: String,
    registration: String,
    reply_subject: String,
    correlation: String,
    expires_at: Timestamp,
    msg_id: String,
    payload: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RelayAcknowledgement {
    version: u8,
    direction: String,
    route: String,
    ingress_computer: String,
    destination_computer: String,
    correlation: String,
    msg_id: String,
    expires_at: Timestamp,
    status: RelayAckStatus,
}

/// Failure while executing or validating a cross-computer conversation relay.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayError {
    #[error("relay configuration invalid: {0}")]
    InvalidConfig(String),
    #[error("destination rejected conversation submission: {0}")]
    Rejected(String),
    #[error("conversation relay unavailable: {0}")]
    Unavailable(String),
}

/// Pinned XKey parameters on the ingress side of a remote conversation route.
pub struct IngressRelayKeys<'a> {
    pub ingress_private_seed: &'a str,
    pub ingress_public_key: &'a str,
    pub destination_public_key: &'a str,
}

/// Pinned destination-side responder identity and XKey pair for one remote route.
#[derive(Clone)]
pub struct DestinationRelayRoute {
    pub route: ConversationRoute,
    pub destination_private_seed: String,
    pub destination_public_key: String,
    pub ingress_public_key: String,
}

impl std::fmt::Debug for DestinationRelayRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DestinationRelayRoute")
            .field("route", &self.route.route)
            .field("company", &self.route.company)
            .field("connector", &self.route.connector)
            .finish_non_exhaustive()
    }
}

/// Publish an accepted conversation submission to local `INSTRUKT_CONVERSATIONS`
/// within `deadline`, requiring JetStream `PubAck` naming `INSTRUKT_CONVERSATIONS`
/// (including recognized duplicates).
pub async fn publish_local_conversation_within(
    client: &NatsClient,
    msg_id: &str,
    payload: Vec<u8>,
    deadline: Instant,
) -> Result<async_nats::jetstream::publish::PublishAck, NatsError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(NatsError::Failed {
            what: "publish",
            detail: "ingress deadline expired before local JetStream publish".into(),
        });
    }
    let ack = client
        .publish_within(
            CONVERSATIONS_SUBJECT,
            message_id(msg_id),
            payload,
            remaining,
        )
        .await?;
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

/// Seal and hand off a verified conversation submission from ingress to a
/// remote destination over `client` within the monotonic `deadline`.
/// Subscribes and flushes the fresh reply subject BEFORE publishing.
pub async fn send_remote_submission(
    client: &NatsClient,
    route: &ConversationRoute,
    keys: IngressRelayKeys<'_>,
    submission: AcceptedConversationSubmission,
    deadline: Instant,
    clock: &(dyn Fn() -> Timestamp + Send + Sync),
) -> Result<(), RelayError> {
    if !route.is_remote() {
        return Err(RelayError::InvalidConfig(
            "remote relay called for a local conversation route".into(),
        ));
    }
    let ingress_kp = parse_and_verify_xkey(keys.ingress_private_seed, keys.ingress_public_key)?;
    let dest_pub = parse_xkey_public(keys.destination_public_key)?;

    let correlation = fresh_correlation_hex()?;
    let ingress_comp = route.ingress_computer.as_str();
    let dest_comp = route.computer.as_str();
    let submit_subject = relay_submit_subject(dest_comp, &route.route);
    let reply_subject = relay_reply_subject(ingress_comp, &route.route, &correlation);

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(RelayError::Unavailable(
            "ingress deadline expired before relay subscribe".into(),
        ));
    }

    let core = client.core_client();
    // 1. Subscribe to the fresh constrained reply subject AND flush BEFORE sending.
    let mut sub = tokio::time::timeout(remaining, core.subscribe(reply_subject.clone()))
        .await
        .map_err(|_| RelayError::Unavailable("relay reply subscribe timed out".into()))?
        .map_err(|err| RelayError::Unavailable(format!("relay reply subscribe failed: {err}")))?;

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(RelayError::Unavailable(
            "ingress deadline expired before relay flush".into(),
        ));
    }
    tokio::time::timeout(remaining, core.flush())
        .await
        .map_err(|_| RelayError::Unavailable("relay subscribe flush timed out".into()))?
        .map_err(|err| RelayError::Unavailable(format!("relay subscribe flush failed: {err}")))?;

    // 2. Seal submission with reciprocal XKey pair.
    let now = clock();
    let remaining_now = deadline.saturating_duration_since(Instant::now());
    if remaining_now.is_zero() {
        return Err(RelayError::Unavailable(
            "ingress deadline expired before relay publish".into(),
        ));
    }
    let expires_at = now
        + SignedDuration::try_from(remaining_now).unwrap_or_else(|_| SignedDuration::from_secs(10));
    let wire = RelaySubmission {
        version: RELAY_PROTOCOL_VERSION,
        direction: DIRECTION_INGRESS_TO_DEST.to_owned(),
        route: route.route.clone(),
        ingress_computer: ingress_comp.to_owned(),
        destination_computer: dest_comp.to_owned(),
        company: route.company.to_string(),
        connector: route.connector.to_string(),
        registration: route.canonical_registration(),
        reply_subject: reply_subject.clone(),
        correlation: correlation.clone(),
        expires_at,
        msg_id: submission.msg_id.clone(),
        payload: submission.payload,
    };
    let plaintext = serde_json::to_vec(&wire)
        .map_err(|err| RelayError::Unavailable(format!("relay encode failed: {err}")))?;
    let sealed = ingress_kp
        .seal(&plaintext, &dest_pub)
        .map_err(|err| RelayError::InvalidConfig(format!("XKey seal failed: {err}")))?;
    if sealed.len() > MAX_RELAY_ENVELOPE_BYTES {
        return Err(RelayError::Rejected(
            "sealed conversation submission exceeds maximum relay size".into(),
        ));
    }

    // 3. Publish sealed submission with constrained reply subject and flush.
    tokio::time::timeout(
        remaining_now,
        core.publish_with_reply(submit_subject, reply_subject, sealed.into()),
    )
    .await
    .map_err(|_| RelayError::Unavailable("relay publish timed out".into()))?
    .map_err(|err| RelayError::Unavailable(format!("relay publish failed: {err}")))?;

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(RelayError::Unavailable(
            "ingress deadline expired before relay publish flush".into(),
        ));
    }
    tokio::time::timeout(remaining, core.flush())
        .await
        .map_err(|_| RelayError::Unavailable("relay publish flush timed out".into()))?
        .map_err(|err| RelayError::Unavailable(format!("relay publish flush failed: {err}")))?;

    // 4. Wait for a valid, authenticated, matching acknowledgement before deadline.
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(RelayError::Unavailable(
                "timed out waiting for destination acknowledgement".into(),
            ));
        }
        let next = tokio::time::timeout(remaining, sub.next())
            .await
            .map_err(|_| {
                RelayError::Unavailable("timed out waiting for destination acknowledgement".into())
            })?;
        let Some(msg) = next else {
            return Err(RelayError::Unavailable(
                "relay reply subscription closed before acknowledgement".into(),
            ));
        };
        if msg.payload.len() > MAX_RELAY_ENVELOPE_BYTES {
            continue;
        }
        let Ok(opened) = ingress_kp.open(&msg.payload, &dest_pub) else {
            tracing::warn!(
                event = "conversation_relay_reply_unauthenticated",
                route = %route.route,
                "discarded relay reply that failed reciprocal XKey verification"
            );
            continue;
        };
        let Ok(ack) = serde_json::from_slice::<RelayAcknowledgement>(&opened) else {
            continue;
        };
        if !validate_ack(&ack, route, &correlation, &submission.msg_id, clock()) {
            tracing::warn!(
                event = "conversation_relay_reply_rejected",
                route = %route.route,
                "discarded stale or mismatched conversation relay acknowledgement"
            );
            continue;
        }
        return match ack.status {
            RelayAckStatus::Accepted => Ok(()),
            RelayAckStatus::Rejected { reason } => Err(RelayError::Rejected(reason)),
            RelayAckStatus::Unavailable { reason } => Err(RelayError::Unavailable(reason)),
        };
    }
}

fn validate_ack(
    ack: &RelayAcknowledgement,
    route: &ConversationRoute,
    expected_correlation: &str,
    expected_msg_id: &str,
    now: Timestamp,
) -> bool {
    ack.version == RELAY_PROTOCOL_VERSION
        && ack.direction == DIRECTION_DEST_TO_INGRESS
        && ack.route == route.route
        && ack.ingress_computer == route.ingress_computer.as_str()
        && ack.destination_computer == route.computer.as_str()
        && ack.correlation == expected_correlation
        && ack.msg_id == expected_msg_id
        && now < ack.expires_at
}

/// Local acceptance handler executed by a destination responder after opening
/// and validating a sealed submission.
pub type LocalAcceptFn = Arc<
    dyn Fn(
            ConversationRoute,
            AcceptedConversationSubmission,
            Instant,
        ) -> Pin<Box<dyn Future<Output = RelayAckStatus> + Send>>
        + Send
        + Sync,
>;

/// Subscribe strictly to the exact destination route subject and handle sealed
/// submissions until `shutdown` signals `true` or the subscription ends.
///
/// Signals `ready` once the exact Core NATS subscription is flushed on the
/// server so tests and supervision know the responder is live.
pub async fn serve_destination_route(
    client: NatsClient,
    target: DestinationRelayRoute,
    accept: LocalAcceptFn,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    mut shutdown: watch::Receiver<bool>,
    ready: Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<(), RelayError> {
    let dest_kp = parse_and_verify_xkey(
        &target.destination_private_seed,
        &target.destination_public_key,
    )?;
    let ingress_pub = parse_xkey_public(&target.ingress_public_key)?;

    let subject = relay_submit_subject(target.route.computer.as_str(), &target.route.route);
    let core = client.core_client();
    let mut sub = core
        .subscribe(subject.clone())
        .await
        .map_err(|err| RelayError::Unavailable(format!("relay subscribe failed: {err}")))?;
    core.flush()
        .await
        .map_err(|err| RelayError::Unavailable(format!("relay subscribe flush failed: {err}")))?;

    if let Some(tx) = ready {
        let _ = tx.send(());
    }

    let expected_registration = target.route.canonical_registration();
    let expected_company = target.route.company.to_string();
    let expected_connector = target.route.connector.to_string();

    loop {
        let msg = tokio::select! {
            biased;
            () = async { let _ = shutdown.wait_for(|stop| *stop).await; } => {
                let _ = sub.unsubscribe().await;
                return Ok(());
            }
            next = sub.next() => match next {
                Some(msg) => msg,
                None => return Err(RelayError::Unavailable("relay subscription ended".into())),
            }
        };

        if msg.payload.len() > MAX_RELAY_ENVELOPE_BYTES {
            continue;
        }
        let Ok(opened) = dest_kp.open(&msg.payload, &ingress_pub) else {
            tracing::warn!(
                event = "conversation_relay_submission_unauthenticated",
                route = %target.route.route,
                "ignored relay submission that failed reciprocal XKey verification"
            );
            continue;
        };
        let Ok(sub_msg) = serde_json::from_slice::<RelaySubmission>(&opened) else {
            continue;
        };
        let now = clock();
        if !validate_submission(
            &sub_msg,
            &target.route,
            &expected_company,
            &expected_connector,
            &expected_registration,
            msg.reply.as_deref(),
            now,
        ) {
            tracing::warn!(
                event = "conversation_relay_submission_rejected",
                route = %target.route.route,
                "ignored invalid, stale, or mismatched conversation relay submission"
            );
            continue;
        }

        let remaining_signed = sub_msg.expires_at.duration_since(now);
        let remaining = Duration::try_from(remaining_signed)
            .unwrap_or(Duration::ZERO)
            .min(Duration::from_secs(10));
        if remaining.is_zero() {
            continue;
        }
        let deadline = Instant::now() + remaining;

        let status = accept(
            target.route.clone(),
            AcceptedConversationSubmission {
                msg_id: sub_msg.msg_id.clone(),
                payload: sub_msg.payload,
            },
            deadline,
        )
        .await;

        let ack = RelayAcknowledgement {
            version: RELAY_PROTOCOL_VERSION,
            direction: DIRECTION_DEST_TO_INGRESS.to_owned(),
            route: target.route.route.clone(),
            ingress_computer: target.route.ingress_computer.as_str().to_owned(),
            destination_computer: target.route.computer.as_str().to_owned(),
            correlation: sub_msg.correlation,
            msg_id: sub_msg.msg_id,
            expires_at: sub_msg.expires_at,
            status,
        };
        if let Ok(plain) = serde_json::to_vec(&ack)
            && let Ok(sealed) = dest_kp.seal(&plain, &ingress_pub)
        {
            let _ = core.publish(sub_msg.reply_subject, sealed.into()).await;
            let _ = core.flush().await;
        }
    }
}

fn validate_submission(
    sub: &RelaySubmission,
    route: &ConversationRoute,
    expected_company: &str,
    expected_connector: &str,
    expected_registration: &str,
    nats_reply: Option<&str>,
    now: Timestamp,
) -> bool {
    if sub.version != RELAY_PROTOCOL_VERSION
        || sub.direction != DIRECTION_INGRESS_TO_DEST
        || sub.route != route.route
        || sub.ingress_computer != route.ingress_computer.as_str()
        || sub.destination_computer != route.computer.as_str()
        || sub.company != expected_company
        || sub.connector != expected_connector
        || sub.registration != expected_registration
        || sub.msg_id.trim().is_empty()
        || now >= sub.expires_at
    {
        return false;
    }
    if !is_hex_correlation(&sub.correlation) {
        return false;
    }
    let expected_reply = relay_reply_subject(
        route.ingress_computer.as_str(),
        &route.route,
        &sub.correlation,
    );
    sub.reply_subject == expected_reply && nats_reply == Some(expected_reply.as_str())
}

fn is_hex_correlation(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn fresh_correlation_hex() -> Result<String, RelayError> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes)
        .map_err(|_| RelayError::Unavailable("CSPRNG unavailable for relay correlation".into()))?;
    Ok(hex::encode(bytes))
}

fn parse_and_verify_xkey(seed: &str, expected_public: &str) -> Result<XKey, RelayError> {
    let kp = XKey::from_seed(seed.trim())
        .map_err(|_| RelayError::InvalidConfig("invalid NATS XKey private seed".into()))?;
    if kp.public_key() != expected_public.trim() {
        return Err(RelayError::InvalidConfig(
            "configured private XKey seed does not match its pinned public key".into(),
        ));
    }
    Ok(kp)
}

fn parse_xkey_public(public: &str) -> Result<XKey, RelayError> {
    XKey::from_public_key(public.trim())
        .map_err(|_| RelayError::InvalidConfig("invalid peer NATS XKey public key".into()))
}
