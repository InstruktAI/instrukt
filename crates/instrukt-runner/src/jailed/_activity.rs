//! Live per-conversation activity streaming for jailed turns over local NATS
//! JetStream (`INSTRUKT_JAILED_ACTIVITY`) and in-process subscribers.
//!
//! Security invariant: raw internal model reasoning summaries and credentials
//! never enter this stream. Tool events are emitted strictly by the guest
//! command proxy.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_nats::jetstream::stream;
use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::transport::{EventScope, EventTransport, NatsError};

/// Bounded local-only JetStream stream holding live jailed turn activity.
pub const JAILED_ACTIVITY_STREAM: &str = "INSTRUKT_JAILED_ACTIVITY";

/// Subject wildcard owned by `INSTRUKT_JAILED_ACTIVITY` (single-token wildcard
/// matching `instrukt.local.jailed.<conversation-id>.activity`).
pub const JAILED_ACTIVITY_SUBJECT_PATTERN: &str = "instrukt.local.jailed.*.activity";

/// Retention window for ephemeral live activity messages (reload reads SQLite).
const ACTIVITY_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Maximum retained activity frames per conversation subject.
const ACTIVITY_MAX_PER_SUBJECT: i64 = 500;

/// Canonical NATS subject for one jailed conversation's live activity stream.
pub fn activity_subject(conversation_id: &str) -> String {
    format!("instrukt.local.jailed.{conversation_id}.activity")
}

/// One live activity frame emitted during a jailed turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ActivityEvent {
    Working {
        conversation_id: String,
        turn_id: String,
        attempt: u32,
        provider: String,
        model: String,
        timestamp: String,
    },
    ToolStarted {
        conversation_id: String,
        turn_id: String,
        attempt: u32,
        step_id: i64,
        tool_kind: String,
        tool_target: String,
        timestamp: String,
    },
    ToolCompleted {
        conversation_id: String,
        turn_id: String,
        attempt: u32,
        step_id: i64,
        tool_kind: String,
        tool_target: String,
        decision: String,
        outcome: String,
        output_preview: String,
        timestamp: String,
    },
    TextDelta {
        conversation_id: String,
        turn_id: String,
        attempt: u32,
        delta: String,
    },
    AttemptReset {
        conversation_id: String,
        turn_id: String,
        failed_attempt: u32,
        next_attempt: u32,
        timestamp: String,
    },
    Completed {
        conversation_id: String,
        turn_id: String,
        attempt: u32,
        provider: String,
        model: String,
        reply_text: String,
        timestamp: String,
    },
    Failed {
        conversation_id: String,
        turn_id: String,
        summary: String,
        timestamp: String,
    },
    VerificationCompleted {
        conversation_id: String,
        company: String,
        connector: String,
        channel_ref: String,
        timestamp: String,
    },
}

/// Sink receiving real-time jailed turn activity frames.
pub trait ActivitySink: Send + Sync {
    fn emit(&self, event: ActivityEvent);
}

/// No-op sink when callers only need durable SQLite state.
#[derive(Debug, Default)]
pub struct NullActivitySink;

impl ActivitySink for NullActivitySink {
    fn emit(&self, _event: ActivityEvent) {}
}

/// In-memory recording sink for deterministic tests and CLI JSON output.
#[derive(Debug, Default, Clone)]
pub struct RecordingActivitySink {
    events: Arc<Mutex<Vec<ActivityEvent>>>,
}

impl RecordingActivitySink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> Vec<ActivityEvent> {
        self.events
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

impl ActivitySink for RecordingActivitySink {
    fn emit(&self, event: ActivityEvent) {
        if let Ok(mut guard) = self.events.lock() {
            guard.push(event);
        }
    }
}

/// Provisions `INSTRUKT_JAILED_ACTIVITY` on the local NATS JetStream endpoint.
pub fn prepare_activity_stream(
    transport: &EventTransport,
) -> Result<crate::transport::NatsClient, crate::transport::TransportError> {
    let client = transport.endpoint(EventScope::Local)?;
    client.ensure_stream(stream::Config {
        name: JAILED_ACTIVITY_STREAM.into(),
        subjects: vec![JAILED_ACTIVITY_SUBJECT_PATTERN.into()],
        max_age: ACTIVITY_MAX_AGE,
        max_messages_per_subject: ACTIVITY_MAX_PER_SUBJECT,
        discard: stream::DiscardPolicy::Old,
        allow_direct: true,
        ..Default::default()
    })?;
    Ok(client)
}

/// Publishes jailed activity frames onto local NATS JetStream (`INSTRUKT_JAILED_ACTIVITY`).
#[derive(Clone)]
pub struct NatsActivitySink {
    client: crate::transport::NatsClient,
}

impl NatsActivitySink {
    pub fn new(client: crate::transport::NatsClient) -> Self {
        Self { client }
    }

    pub fn publish_checked(&self, event: &ActivityEvent) -> Result<(), NatsError> {
        let subject = match event {
            ActivityEvent::Working {
                conversation_id, ..
            }
            | ActivityEvent::ToolStarted {
                conversation_id, ..
            }
            | ActivityEvent::ToolCompleted {
                conversation_id, ..
            }
            | ActivityEvent::TextDelta {
                conversation_id, ..
            }
            | ActivityEvent::AttemptReset {
                conversation_id, ..
            }
            | ActivityEvent::Completed {
                conversation_id, ..
            }
            | ActivityEvent::Failed {
                conversation_id, ..
            } => activity_subject(conversation_id),
            // Route VerificationCompleted under `channel_ref` (`hdch_<hex>`)
            // so the NATS subject is always a single safe token matching
            // `instrukt.local.jailed.*.activity` regardless of connector
            // conversation ID syntax, while `conversation_id` inside the
            // payload carries the connector conversation ID.
            ActivityEvent::VerificationCompleted { channel_ref, .. } => {
                activity_subject(channel_ref)
            }
        };
        let payload = serde_json::to_vec(event).map_err(|e| NatsError::Failed {
            what: "encode jailed activity event",
            detail: e.to_string(),
        })?;
        self.client
            .publish(&subject, async_nats::HeaderMap::new(), payload)?;
        Ok(())
    }
}

impl ActivitySink for NatsActivitySink {
    fn emit(&self, event: ActivityEvent) {
        if let Err(error) = self.publish_checked(&event) {
            tracing::warn!(
                event = "jailed_activity_publish_failed",
                error = %error,
                "failed to publish jailed activity frame to local NATS"
            );
        }
    }
}

/// Connects to the local NATS JetStream endpoint configured on `home`,
/// ensures `INSTRUKT_JAILED_ACTIVITY` exists, and returns a [`NatsActivitySink`].
/// Returns `None` when the home does not configure local NATS; logs a warning
/// and returns `None` if local NATS is configured but momentarily unreachable.
pub fn connect_local_activity_sink(home: &Home) -> Option<NatsActivitySink> {
    let config = Configuration::load_global(home).ok()?;
    let declared = config.nats_declaration().ok()??;
    declared.local_url.as_ref()?;
    let transport = match EventTransport::from_config(&config) {
        Ok(t) => t,
        Err(error) => {
            tracing::warn!(
                event = "jailed_activity_nats_config_error",
                error = %error,
                "could not initialize local NATS transport for INSTRUKT_JAILED_ACTIVITY"
            );
            return None;
        }
    };
    match prepare_activity_stream(&transport) {
        Ok(client) => Some(NatsActivitySink::new(client)),
        Err(error) => {
            tracing::warn!(
                event = "jailed_activity_nats_unavailable",
                error = %error,
                "local NATS unavailable; live jailed activity events will not stream to INSTRUKT_JAILED_ACTIVITY for this turn"
            );
            None
        }
    }
}

/// Best-effort emits a `VerificationCompleted` frame onto local
/// `INSTRUKT_JAILED_ACTIVITY` carrying the originating connector
/// `conversation` ID alongside `company`, `connector`, and `channel_ref`
/// (routed on NATS subject `instrukt.local.jailed.<channel_ref>.activity`) so
/// live channel stream listeners such as `website-chat-widget` can validate
/// company/connector/sender ownership and resume the exact open chat without
/// ever placing visitor email addresses on the NATS bus.
pub fn emit_verification_completed(
    home: &Home,
    company: &str,
    connector: &str,
    conversation: &str,
    channel_ref: &str,
    now: Timestamp,
) {
    let Some(sink) = connect_local_activity_sink(home) else {
        return;
    };
    sink.emit(ActivityEvent::VerificationCompleted {
        conversation_id: conversation.to_owned(),
        company: company.to_owned(),
        connector: connector.to_owned(),
        channel_ref: channel_ref.to_owned(),
        timestamp: now_iso(now),
    });
}

/// Forwards each activity event to a primary caller sink and an optional
/// local NATS JetStream sink.
pub(crate) struct FanoutActivitySink<'a> {
    primary: &'a dyn ActivitySink,
    nats: Option<NatsActivitySink>,
}

impl<'a> FanoutActivitySink<'a> {
    pub(crate) fn new(primary: &'a dyn ActivitySink, nats: Option<NatsActivitySink>) -> Self {
        Self { primary, nats }
    }
}

impl ActivitySink for FanoutActivitySink<'_> {
    fn emit(&self, event: ActivityEvent) {
        if let Some(nats) = self.nats.as_ref() {
            nats.emit(event.clone());
        }
        self.primary.emit(event);
    }
}

/// Formats a bounded preview of tool output for live activity streaming.
pub(crate) fn preview_output(text: &str) -> String {
    const MAX_PREVIEW_CHARS: usize = 512;
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_PREVIEW_CHARS {
        trimmed.to_owned()
    } else {
        let mut s: String = trimmed.chars().take(MAX_PREVIEW_CHARS).collect();
        s.push('…');
        s
    }
}

pub(crate) fn now_iso(now: Timestamp) -> String {
    now.to_string()
}

/// Best-effort purges ephemeral live-activity frames for erased conversation
/// subjects from local `INSTRUKT_JAILED_ACTIVITY` when local NATS is configured
/// and reachable. Never fails a completed SQLite GDPR erasure.
pub fn purge_conversation_activity(home: &Home, conversation_ids: &[String]) {
    if conversation_ids.is_empty() {
        return;
    }
    let Ok(config) = Configuration::load_global(home) else {
        return;
    };
    let Ok(Some(declared)) = config.nats_declaration() else {
        return;
    };
    if declared.local_url.is_none() {
        return;
    }
    let Ok(transport) = EventTransport::from_config(&config) else {
        return;
    };
    let Ok(client) = transport.endpoint(EventScope::Local) else {
        return;
    };
    let js = client.jetstream().clone();
    let subjects: Vec<String> = conversation_ids
        .iter()
        .map(|id| activity_subject(id))
        .collect();
    let _ = crate::transport::nats::wait("purge jailed activity subjects", async move {
        let Ok(stream) = js.get_stream(JAILED_ACTIVITY_STREAM).await else {
            return Ok(());
        };
        for subject in subjects {
            let _ = stream.purge().filter(subject).await;
        }
        Ok(())
    });
}
