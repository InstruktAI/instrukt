//! Dedicated bounded cluster JetStream stream (`INSTRUKT_FEEDBACK`) and
//! durable pull consumer (`feedback-curator`) for product feedback
//! (`project/instrukt/spec/feature/runner/product-feedback`).

use std::time::Duration;

use async_nats::HeaderMap;
use async_nats::header::{NATS_EXPECTED_STREAM, NATS_MESSAGE_ID};
use async_nats::jetstream::{consumer, publish::PublishAck, stream};
use instrukt_core::config::{Configuration, NatsClusterEndpoint};
use instrukt_core::home::Home;

use crate::transport::{NatsClient, NatsError};

/// Dedicated cluster JetStream stream name, structurally separate from domain events.
pub const FEEDBACK_STREAM: &str = "INSTRUKT_FEEDBACK";

/// Exact subject accepted by [`FEEDBACK_STREAM`].
pub const FEEDBACK_SUBJECT: &str = "instrukt.feedback.v1";

/// Durable pull consumer owned by nightly curation.
pub const FEEDBACK_CONSUMER: &str = "feedback-curator";

/// Strict stream message bound (with `DiscardNew`, preserving older queued notes).
pub const FEEDBACK_MAX_MESSAGES: i64 = 16;

/// Maximum stream message retention age.
pub const FEEDBACK_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Durable consumer `AckWait`; strictly exceeds the curation pass bound.
pub const FEEDBACK_ACK_WAIT: Duration = Duration::from_secs(60 * 60);

/// Maximum broker message size (wire envelope plus broker headers).
pub const FEEDBACK_MAX_MSG_SIZE: i32 = 16 * 1024;

/// Default connect/inspection timeout for feedback cluster NATS calls.
pub const FEEDBACK_CLUSTER_TIMEOUT: Duration = Duration::from_secs(5);

/// Desired stream specification for `INSTRUKT_FEEDBACK`.
pub fn desired_stream_config() -> stream::Config {
    stream::Config {
        name: FEEDBACK_STREAM.into(),
        subjects: vec![FEEDBACK_SUBJECT.into()],
        retention: stream::RetentionPolicy::WorkQueue,
        discard: stream::DiscardPolicy::New,
        max_messages: FEEDBACK_MAX_MESSAGES,
        max_age: FEEDBACK_MAX_AGE,
        max_message_size: FEEDBACK_MAX_MSG_SIZE,
        storage: stream::StorageType::File,
        ..Default::default()
    }
}

/// Desired durable pull consumer specification for `feedback-curator`.
pub fn desired_consumer_config() -> consumer::pull::Config {
    consumer::pull::Config {
        durable_name: Some(FEEDBACK_CONSUMER.into()),
        filter_subject: FEEDBACK_SUBJECT.into(),
        deliver_policy: consumer::DeliverPolicy::All,
        ack_policy: consumer::AckPolicy::Explicit,
        ack_wait: FEEDBACK_ACK_WAIT,
        max_ack_pending: FEEDBACK_MAX_MESSAGES,
        // Unlimited deliveries (`-1`): retryable screening/runtime outages must
        // not silently drop submissions before a successful handoff.
        max_deliver: -1,
        ..Default::default()
    }
}

/// Read-only inspection result for the feedback cluster stream and durable reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackStreamInspection {
    /// Both [`FEEDBACK_STREAM`] and [`FEEDBACK_CONSUMER`] exist with compatible settings.
    Ready,
    /// [`FEEDBACK_STREAM`] (and therefore its durable reader) is absent.
    MissingStream,
    /// [`FEEDBACK_STREAM`] exists and is compatible, but [`FEEDBACK_CONSUMER`] is absent.
    MissingConsumer,
    /// Existing stream or durable consumer has incompatible settings; installation
    /// refuses to shrink, overwrite, or reset cursor position.
    Incompatible(Vec<String>),
}

/// Connects to the configured TLS-first cluster NATS endpoint using global
/// `nats.seed` (without requiring `nats.local.url`).
pub fn connect_feedback_cluster_sync(
    home: &Home,
    cluster: &NatsClusterEndpoint,
    timeout: Duration,
) -> Result<NatsClient, anyhow::Error> {
    let seed = Configuration::load_global(home)?.nats_seed()?;
    crate::transport::nats::wait(
        "feedback cluster connect",
        NatsClient::connect_cluster_tls_within(cluster, &seed, timeout),
    )
    .map_err(anyhow::Error::from)
}

/// Pure read-only inspection of `INSTRUKT_FEEDBACK` and `feedback-curator`.
pub fn inspect_feedback_stream(client: &NatsClient) -> Result<FeedbackStreamInspection, NatsError> {
    let Some(stream_info) = client.stream_info(FEEDBACK_STREAM)? else {
        return Ok(FeedbackStreamInspection::MissingStream);
    };

    let mut incompatibilities = check_stream_compatibility(&stream_info.config);
    let consumer_info = client.consumer_info(FEEDBACK_STREAM, FEEDBACK_CONSUMER)?;
    if let Some(ref info) = consumer_info {
        incompatibilities.extend(check_consumer_compatibility(&info.config));
    }

    if !incompatibilities.is_empty() {
        return Ok(FeedbackStreamInspection::Incompatible(incompatibilities));
    }
    if consumer_info.is_none() {
        return Ok(FeedbackStreamInspection::MissingConsumer);
    }
    Ok(FeedbackStreamInspection::Ready)
}

/// Converges missing `INSTRUKT_FEEDBACK` stream and `feedback-curator` durable
/// consumer without ever shrinking or overwriting an existing incompatible
/// stream or resetting an existing durable reader's cursor.
pub fn converge_feedback_stream(client: &NatsClient) -> Result<(), anyhow::Error> {
    match inspect_feedback_stream(client)? {
        FeedbackStreamInspection::Ready => Ok(()),
        FeedbackStreamInspection::Incompatible(reasons) => {
            anyhow::bail!(
                "existing feedback stream/consumer is incompatible ({}); resolve manually without resetting cursor",
                reasons.join("; ")
            )
        }
        FeedbackStreamInspection::MissingStream => {
            client.create_stream(desired_stream_config())?;
            client.ensure_consumer(FEEDBACK_STREAM, desired_consumer_config())?;
            Ok(())
        }
        FeedbackStreamInspection::MissingConsumer => {
            client.ensure_consumer(FEEDBACK_STREAM, desired_consumer_config())?;
            Ok(())
        }
    }
}

/// Publishes one canonical JSON feedback payload directly to `INSTRUKT_FEEDBACK`
/// with a fresh server-generated opaque `Nats-Msg-Id` and `Nats-Expected-Stream`,
/// returning `Ok(PubAck)` only after confirming the expected stream accepted it.
pub async fn publish_feedback_within(
    client: &NatsClient,
    payload: Vec<u8>,
    timeout: Duration,
) -> Result<PublishAck, NatsError> {
    let msg_id = instrukt_core::machine::random_hex(16).map_err(|error| NatsError::Failed {
        what: "feedback publish",
        detail: format!("cannot allocate opaque message id: {error}"),
    })?;
    let mut headers = HeaderMap::new();
    headers.insert(NATS_MESSAGE_ID, msg_id.as_str());
    headers.insert(NATS_EXPECTED_STREAM, FEEDBACK_STREAM);

    let ack = client
        .publish_within(FEEDBACK_SUBJECT, headers, payload, timeout)
        .await?;
    if ack.stream != FEEDBACK_STREAM {
        return Err(NatsError::Failed {
            what: "feedback publish",
            detail: format!(
                "unexpected JetStream acknowledgement stream `{}` (expected `{FEEDBACK_STREAM}`)",
                ack.stream
            ),
        });
    }
    Ok(ack)
}

fn check_stream_compatibility(cfg: &stream::Config) -> Vec<String> {
    let mut issues = Vec::new();
    if cfg.subjects != vec![FEEDBACK_SUBJECT.to_owned()] {
        issues.push(format!(
            "stream {FEEDBACK_STREAM} subjects {:?} do not match [{FEEDBACK_SUBJECT:?}]",
            cfg.subjects
        ));
    }
    if cfg.retention != stream::RetentionPolicy::WorkQueue {
        issues.push(format!(
            "stream {FEEDBACK_STREAM} retention is {:?}, expected WorkQueue",
            cfg.retention
        ));
    }
    if cfg.discard != stream::DiscardPolicy::New {
        issues.push(format!(
            "stream {FEEDBACK_STREAM} discard policy is {:?}, expected DiscardNew",
            cfg.discard
        ));
    }
    if cfg.max_messages != FEEDBACK_MAX_MESSAGES {
        issues.push(format!(
            "stream {FEEDBACK_STREAM} max_messages is {}, expected {FEEDBACK_MAX_MESSAGES}",
            cfg.max_messages
        ));
    }
    if cfg.max_age != FEEDBACK_MAX_AGE {
        issues.push(format!(
            "stream {FEEDBACK_STREAM} max_age is {:?}, expected {:?}",
            cfg.max_age, FEEDBACK_MAX_AGE
        ));
    }
    let min_size = i32::try_from(super::MAX_FEEDBACK_WIRE_BYTES).unwrap_or(8192);
    if cfg.max_message_size < min_size || cfg.max_message_size > FEEDBACK_MAX_MSG_SIZE {
        issues.push(format!(
            "stream {FEEDBACK_STREAM} max_message_size is {}, expected {min_size}..={FEEDBACK_MAX_MSG_SIZE}",
            cfg.max_message_size
        ));
    }
    issues
}

fn check_consumer_compatibility(cfg: &consumer::Config) -> Vec<String> {
    let mut issues = Vec::new();
    if cfg.filter_subject != FEEDBACK_SUBJECT {
        issues.push(format!(
            "consumer {FEEDBACK_CONSUMER} filter_subject is `{}`, expected `{FEEDBACK_SUBJECT}`",
            cfg.filter_subject
        ));
    }
    if cfg.ack_policy != consumer::AckPolicy::Explicit {
        issues.push(format!(
            "consumer {FEEDBACK_CONSUMER} ack_policy is {:?}, expected Explicit",
            cfg.ack_policy
        ));
    }
    if cfg.ack_wait != FEEDBACK_ACK_WAIT {
        issues.push(format!(
            "consumer {FEEDBACK_CONSUMER} ack_wait is {:?}, expected {:?}",
            cfg.ack_wait, FEEDBACK_ACK_WAIT
        ));
    }
    if cfg.max_ack_pending < FEEDBACK_MAX_MESSAGES {
        issues.push(format!(
            "consumer {FEEDBACK_CONSUMER} max_ack_pending is {}, expected >= {FEEDBACK_MAX_MESSAGES}",
            cfg.max_ack_pending
        ));
    }
    if cfg.max_deliver > 0 {
        issues.push(format!(
            "consumer {FEEDBACK_CONSUMER} max_deliver is {}, expected unlimited (-1)",
            cfg.max_deliver
        ));
    }
    issues
}
