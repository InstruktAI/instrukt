//! In-memory SSE stream hub, `INSTRUKT_JAILED_ACTIVITY` live activity bridge,
//! and late-reply transactional email dispatch for the website chat connector.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_nats::jetstream::consumer::pull;
use futures_util::StreamExt;
use instrukt_core::config::{Admitted, Configuration};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::CallMeter;
use instrukt_runner::interfaces::CompanyError;
use instrukt_runner::jailed::{
    ActivityEvent, JAILED_ACTIVITY_STREAM, JAILED_ACTIVITY_SUBJECT_PATTERN, prepare_activity_stream,
};
use instrukt_runner::transport::EventTransport;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

use crate::mail::{self, MailBody, MailContext, MailError, MailRequest};

use super::_markdown::{BlockNode, RenderPolicy, canonical_https_origin, render_markdown};
use super::_store::{self, ChatAuthor, StoredMessage};
use super::_verification::VisitorVerification;

/// Maximum concurrent SSE streams allowed for a single conversation.
pub const MAX_STREAMS_PER_CONVERSATION: usize = 3;

/// Maximum total concurrent SSE streams hosted by one runner process.
pub const MAX_TOTAL_STREAMS: usize = 512;

/// Periodic SSE comment interval keeping streams alive through Cloudflare
/// Tunnel's ~100s idle timeout.
pub const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// Per-subscriber channel capacity before slow readers drop activity frames.
const SUBSCRIBER_BUFFER: usize = 64;

/// Allow-listed live activity projection emitted to the browser widget.
/// Never carries model reasoning summaries, internal provider/model names,
/// raw `TextDelta` fragments, or internal failure diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WidgetActivity {
    Working {
        turn_id: String,
        timestamp: String,
    },
    ToolStarted {
        turn_id: String,
        step_id: i64,
        tool_kind: String,
        tool_target: String,
        timestamp: String,
    },
    ToolCompleted {
        turn_id: String,
        step_id: i64,
        tool_kind: String,
        tool_target: String,
        decision: String,
        outcome: String,
        output_preview: String,
        timestamp: String,
    },
    Idle {
        turn_id: String,
        timestamp: String,
    },
}

/// Projects one `INSTRUKT_JAILED_ACTIVITY` frame into the strict allow-listed
/// widget activity payload, returning `(conversation_id, projected_activity)`.
pub fn project_activity(event: &ActivityEvent) -> (&str, WidgetActivity) {
    match event {
        ActivityEvent::Working {
            conversation_id,
            turn_id,
            timestamp,
            ..
        } => (
            conversation_id.as_str(),
            WidgetActivity::Working {
                turn_id: turn_id.clone(),
                timestamp: timestamp.clone(),
            },
        ),
        ActivityEvent::TextDelta {
            conversation_id,
            turn_id,
            ..
        } => (
            conversation_id.as_str(),
            WidgetActivity::Working {
                turn_id: turn_id.clone(),
                timestamp: String::new(),
            },
        ),
        ActivityEvent::AttemptReset {
            conversation_id,
            turn_id,
            timestamp,
            ..
        } => (
            conversation_id.as_str(),
            WidgetActivity::Working {
                turn_id: turn_id.clone(),
                timestamp: timestamp.clone(),
            },
        ),
        ActivityEvent::ToolStarted {
            conversation_id,
            turn_id,
            step_id,
            tool_kind,
            tool_target,
            timestamp,
            ..
        } => (
            conversation_id.as_str(),
            WidgetActivity::ToolStarted {
                turn_id: turn_id.clone(),
                step_id: *step_id,
                tool_kind: tool_kind.clone(),
                tool_target: tool_target.clone(),
                timestamp: timestamp.clone(),
            },
        ),
        ActivityEvent::ToolCompleted {
            conversation_id,
            turn_id,
            step_id,
            tool_kind,
            tool_target,
            decision,
            outcome,
            output_preview,
            timestamp,
            ..
        } => (
            conversation_id.as_str(),
            WidgetActivity::ToolCompleted {
                turn_id: turn_id.clone(),
                step_id: *step_id,
                tool_kind: tool_kind.clone(),
                tool_target: tool_target.clone(),
                decision: decision.clone(),
                outcome: outcome.clone(),
                output_preview: output_preview.clone(),
                timestamp: timestamp.clone(),
            },
        ),
        // Completed.reply_text is ignored here because the final answer arrives
        // through the website chat transcript (`company.website_chat.reply_posted`).
        ActivityEvent::Completed {
            conversation_id,
            turn_id,
            timestamp,
            ..
        } => (
            conversation_id.as_str(),
            WidgetActivity::Idle {
                turn_id: turn_id.clone(),
                timestamp: timestamp.clone(),
            },
        ),
        // Failed.summary is stripped so internal provider errors stay private.
        ActivityEvent::Failed {
            conversation_id,
            turn_id,
            timestamp,
            ..
        } => (
            conversation_id.as_str(),
            WidgetActivity::Idle {
                turn_id: turn_id.clone(),
                timestamp: timestamp.clone(),
            },
        ),
        ActivityEvent::VerificationCompleted {
            conversation_id,
            timestamp,
            ..
        } => (
            conversation_id.as_str(),
            WidgetActivity::Working {
                turn_id: String::new(),
                timestamp: timestamp.clone(),
            },
        ),
    }
}

/// Serialized JSON payload for a transcript message frame (`event: message`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireMessage {
    pub seq: i64,
    pub author: String,
    pub body: String,
    pub ast: Vec<BlockNode>,
    pub created_at: String,
}

impl WireMessage {
    pub fn from_stored(msg: &StoredMessage, policy: &RenderPolicy) -> Self {
        Self {
            seq: msg.seq,
            author: msg.author.as_str().to_owned(),
            body: msg.body.clone(),
            ast: render_markdown(&msg.body, policy),
            created_at: msg.created_at.to_string(),
        }
    }
}

/// Serialized JSON payload for a live verification resume frame (`event: verified`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireVerified {
    pub seq: i64,
    pub text: String,
    pub created_at: String,
}

/// One SSE frame pushed over an open browser stream.
#[derive(Debug, Clone)]
pub enum SseFrame {
    Message(WireMessage),
    Verified(WireVerified),
    Activity(WidgetActivity),
}

impl SseFrame {
    /// Sequence ID when this frame represents a persisted transcript row.
    /// Activity frames return `None` so they never advance `Last-Event-ID`.
    pub fn seq(&self) -> Option<i64> {
        match self {
            Self::Message(msg) => Some(msg.seq),
            Self::Verified(v) => Some(v.seq),
            Self::Activity(_) => None,
        }
    }

    /// Formats the frame using standard SSE wire framing.
    pub fn encode_sse(&self) -> Result<String, serde_json::Error> {
        match self {
            Self::Message(msg) => {
                let data = serde_json::to_string(msg)?;
                Ok(format!("id: {}\nevent: message\ndata: {data}\n\n", msg.seq))
            }
            Self::Verified(v) => {
                let data = serde_json::to_string(v)?;
                Ok(format!("id: {}\nevent: verified\ndata: {data}\n\n", v.seq))
            }
            Self::Activity(act) => {
                let data = serde_json::to_string(act)?;
                Ok(format!("event: activity\ndata: {data}\n\n"))
            }
        }
    }
}

/// Reason a new SSE stream subscription was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubFull {
    PerConversationLimit,
    GlobalLimit,
}

struct SubscriberEntry {
    id: u64,
    tx: mpsc::Sender<SseFrame>,
}

/// Process-local in-memory hub mapping conversation IDs to live SSE streams.
pub struct WebsiteChatHub {
    subscribers: Mutex<HashMap<String, Vec<SubscriberEntry>>>,
    global_permits: Arc<Semaphore>,
    next_id: AtomicU64,
    max_per_conversation: usize,
    activity_bridge_started: AtomicBool,
}

impl Default for WebsiteChatHub {
    fn default() -> Self {
        Self::new(MAX_STREAMS_PER_CONVERSATION, MAX_TOTAL_STREAMS)
    }
}

impl WebsiteChatHub {
    pub fn new(max_per_conversation: usize, max_total_streams: usize) -> Self {
        Self {
            subscribers: Mutex::new(HashMap::new()),
            global_permits: Arc::new(Semaphore::new(max_total_streams)),
            next_id: AtomicU64::new(1),
            max_per_conversation,
            activity_bridge_started: AtomicBool::new(false),
        }
    }

    /// Registers one live SSE stream for `conversation_id`, enforcing both
    /// per-conversation and global bounds.
    pub fn subscribe(
        self: &Arc<Self>,
        conversation_id: &str,
    ) -> Result<StreamSubscription, HubFull> {
        let permit = Arc::clone(&self.global_permits)
            .try_acquire_owned()
            .map_err(|_| HubFull::GlobalLimit)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(SUBSCRIBER_BUFFER);
        let mut guard = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entries = guard.entry(conversation_id.to_owned()).or_default();
        entries.retain(|entry| !entry.tx.is_closed());
        if entries.len() >= self.max_per_conversation {
            return Err(HubFull::PerConversationLimit);
        }
        entries.push(SubscriberEntry { id, tx });
        Ok(StreamSubscription {
            hub: Arc::clone(self),
            conversation_id: conversation_id.to_owned(),
            id,
            rx,
            _permit: permit,
        })
    }

    /// Pushes a transcript or verified frame to every connected SSE stream of
    /// `conversation_id`, returning the number of live streams that accepted it.
    pub fn publish_message(&self, conversation_id: &str, frame: SseFrame) -> usize {
        let mut guard = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(entries) = guard.get_mut(conversation_id) else {
            return 0;
        };
        let mut delivered = 0usize;
        entries.retain(|entry| match entry.tx.try_send(frame.clone()) {
            Ok(()) => {
                delivered += 1;
                true
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                // Stream is still actively connected; count it as live so
                // late-reply email is not spuriously sent while connected.
                delivered += 1;
                true
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        });
        if entries.is_empty() {
            guard.remove(conversation_id);
        }
        delivered
    }

    /// Pushes an ephemeral live activity frame to connected SSE streams.
    pub fn publish_activity(&self, conversation_id: &str, activity: WidgetActivity) -> usize {
        self.publish_message(conversation_id, SseFrame::Activity(activity))
    }

    /// Number of currently live SSE streams for `conversation_id`.
    pub fn active_stream_count(&self, conversation_id: &str) -> usize {
        let mut guard = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(entries) = guard.get_mut(conversation_id) else {
            return 0;
        };
        entries.retain(|entry| !entry.tx.is_closed());
        let count = entries.len();
        if count == 0 {
            guard.remove(conversation_id);
        }
        count
    }

    fn unsubscribe(&self, conversation_id: &str, id: u64) {
        let mut guard = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(entries) = guard.get_mut(conversation_id) {
            entries.retain(|entry| entry.id != id && !entry.tx.is_closed());
            if entries.is_empty() {
                guard.remove(conversation_id);
            }
        }
    }

    /// Starts the single per-runner `INSTRUKT_JAILED_ACTIVITY` ordered consumer
    /// bridge if not already started.
    pub fn ensure_activity_bridge(self: &Arc<Self>, home: Home, shutdown: watch::Receiver<bool>) {
        if self
            .activity_bridge_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let hub = Arc::clone(self);
        tokio::spawn(async move {
            run_jailed_activity_bridge(home, hub, shutdown).await;
        });
    }
}

/// Active SSE stream subscription; automatically unregisters on drop.
pub struct StreamSubscription {
    hub: Arc<WebsiteChatHub>,
    conversation_id: String,
    id: u64,
    pub rx: mpsc::Receiver<SseFrame>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for StreamSubscription {
    fn drop(&mut self) {
        self.hub.unsubscribe(&self.conversation_id, self.id);
    }
}

async fn run_jailed_activity_bridge(
    home: Home,
    hub: Arc<WebsiteChatHub>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut consecutive_failures: u32 = 0;
    loop {
        if *shutdown.borrow() {
            return;
        }
        let connect_result = connect_activity_consumer(&home).await;
        match connect_result {
            Ok(mut messages) => {
                consecutive_failures = 0;
                loop {
                    tokio::select! {
                        _ = shutdown.changed() => {
                            if *shutdown.borrow() {
                                return;
                            }
                        }
                        next = messages.next() => {
                            match next {
                                Some(Ok(message)) => {
                                    if let Ok(event) = serde_json::from_slice::<ActivityEvent>(&message.payload) {
                                        handle_bridge_activity_event(&home, &hub, &event).await;
                                    }
                                }
                                Some(Err(err)) => {
                                    tracing::warn!(
                                        event = "website_chat_activity_stream_error",
                                        error = %err,
                                        "jailed activity consumer interrupted; reconnecting"
                                    );
                                    break;
                                }
                                None => break,
                            }
                        }
                    }
                }
            }
            Err(err) => {
                consecutive_failures = consecutive_failures.saturating_add(1);
                if consecutive_failures == 1 || consecutive_failures.is_multiple_of(10) {
                    tracing::warn!(
                        event = "website_chat_activity_bridge_connect_failed",
                        attempts = consecutive_failures,
                        error = %err,
                        "could not connect website chat activity bridge to local NATS; retrying"
                    );
                }
            }
        }
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    return;
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
        }
    }
}

/// Dispatches one `INSTRUKT_JAILED_ACTIVITY` frame into the website chat hub.
///
/// For `VerificationCompleted`, strictly verifies `(company, connector,
/// conversation, visitor:<conversation>)` ownership before persisting the
/// idempotent verified notice and pushing both `event: verified` and a
/// `working` indicator to the originating live SSE stream — preserving
/// company, connector, and sender isolation.
async fn handle_bridge_activity_event(home: &Home, hub: &WebsiteChatHub, event: &ActivityEvent) {
    if let ActivityEvent::VerificationCompleted {
        conversation_id,
        company,
        connector,
        channel_ref,
        timestamp,
    } = event
    {
        let Ok(company_slug) = ProjectSlug::parse(company) else {
            return;
        };
        let expected_sender = format!("visitor:{conversation_id}");
        let expected_ref = instrukt_runner::jailed::channel_ref_for(
            &company_slug,
            connector,
            conversation_id,
            &expected_sender,
        );
        if channel_ref != &expected_ref {
            return;
        }
        let home_bg = home.clone();
        let connector_owned = connector.clone();
        let conv_owned = conversation_id.clone();
        let client_id = format!("verified:{channel_ref}:{timestamp}");
        let now = timestamp
            .parse::<Timestamp>()
            .unwrap_or_else(|_| Timestamp::now());
        let recorded = tokio::task::spawn_blocking(move || {
            match _store::append_verified_notice_and_event(
                &home_bg,
                &company_slug,
                &connector_owned,
                &conv_owned,
                Some(&client_id),
                _store::VERIFIED_NOTICE_TEXT,
                now,
            ) {
                Ok((msg, inserted)) => {
                    if inserted {
                        instrukt_runner::transport::announce(&home_bg, now);
                    }
                    Ok(Some(msg))
                }
                Err(_store::WebsiteStoreError::UnknownConversation(_)) => Ok(None),
                Err(err) => Err(err),
            }
        })
        .await;
        let Ok(Ok(Some(msg))) = recorded else {
            return;
        };
        hub.publish_message(
            conversation_id,
            SseFrame::Verified(WireVerified {
                seq: msg.seq,
                text: msg.body,
                created_at: msg.created_at.to_string(),
            }),
        );
        hub.publish_activity(
            conversation_id,
            WidgetActivity::Working {
                turn_id: String::new(),
                timestamp: timestamp.clone(),
            },
        );
        return;
    }

    let (conv_id, projected) = project_activity(event);
    hub.publish_activity(conv_id, projected);
}

/// Connects to the local NATS JetStream endpoint using the runner's nkey-authenticated
/// [`EventTransport`], ensures `INSTRUKT_JAILED_ACTIVITY` exists, and returns an
/// ordered live activity consumer.
pub async fn connect_activity_consumer(
    home: &Home,
) -> Result<async_nats::jetstream::consumer::pull::Ordered, String> {
    let home_bg = home.clone();
    let nats_client = tokio::task::spawn_blocking(move || {
        let config = Configuration::load_global(&home_bg).map_err(|e| e.to_string())?;
        let declared = config
            .nats_declaration()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "local NATS is not configured".to_owned())?;
        if declared.local_url.is_none() {
            return Err("local NATS URL is not configured".to_owned());
        }
        let transport = EventTransport::from_config(&config).map_err(|e| e.to_string())?;
        prepare_activity_stream(&transport).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    let js = async_nats::jetstream::new(nats_client.core_client());
    let stream = js
        .get_stream(JAILED_ACTIVITY_STREAM)
        .await
        .map_err(|e| e.to_string())?;
    let consumer = stream
        .create_consumer(pull::OrderedConfig {
            filter_subject: JAILED_ACTIVITY_SUBJECT_PATTERN.into(),
            deliver_policy: async_nats::jetstream::consumer::DeliverPolicy::New,
            ..Default::default()
        })
        .await
        .map_err(|e| e.to_string())?;
    consumer.messages().await.map_err(|e| e.to_string())
}

/// Parameters for delivering one persisted `company.website_chat.reply_posted`
/// message either live over SSE or via late-reply transactional email.
pub struct ReplyDeliveryContext<'a> {
    pub home: &'a Home,
    pub hub: &'a WebsiteChatHub,
    pub verification: Option<&'a dyn VisitorVerification>,
    pub meter: &'a CallMeter,
    pub company: &'a ProjectSlug,
    pub connector: &'a str,
    pub conversation: &'a str,
    pub seq: i64,
    pub now: Timestamp,
    /// Optional extra root CA DER for loopback TLS testing.
    pub extra_root_ca_der: Option<&'a [u8]>,
}

/// Outcome of handling one `company.website_chat.reply_posted` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyDeliveryOutcome {
    Missing,
    PushedLive(usize),
    Emailed,
    DeferredToReconnect,
}

/// Delivers one persisted website chat reply:
/// 1. If one or more SSE streams are connected for `conversation`, pushes the
///    rendered frame live and does NOT send an email.
/// 2. If no SSE stream is connected AND the message is an `agent` reply, asks
///    the active email-wall contract for a verified email and delivers via
///    `crate::mail::send`. Transient SMTP failures return `Err` so JetStream
///    retries and dead-letters automatically; unconfigured/withheld mail or
///    absent verification fails closed without breaking chat.
pub async fn deliver_persisted_reply(
    ctx: ReplyDeliveryContext<'_>,
) -> Result<ReplyDeliveryOutcome, CompanyError> {
    let Some((_conv, msg)) = _store::read_message(
        ctx.home,
        ctx.company.as_str(),
        ctx.connector,
        ctx.conversation,
        ctx.seq,
    )
    .map_err(|err| CompanyError(err.to_string()))?
    else {
        return Ok(ReplyDeliveryOutcome::Missing);
    };

    let admitted = Admitted::load(ctx.home)
        .map_err(|err| CompanyError(err.to_string()))?
        .generation;
    let admitted_company = admitted.company(ctx.company);
    let allowed_origins = admitted_company
        .and_then(|c| c.connectors.iter().find(|d| d.key == ctx.connector))
        .and_then(|d| d.entry.get("allowed_origins"))
        .and_then(|v| v.as_sequence())
        .map(|seq| {
            seq.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let connector_origin = admitted
        .global()
        .ingress_url()
        .ok()
        .flatten()
        .and_then(|url| canonical_https_origin(&url));
    let policy = RenderPolicy::new(allowed_origins, connector_origin.as_deref());

    let frame = SseFrame::Message(WireMessage::from_stored(&msg, &policy));
    let delivered = ctx.hub.publish_message(ctx.conversation, frame);
    if delivered > 0 {
        return Ok(ReplyDeliveryOutcome::PushedLive(delivered));
    }

    if msg.author != ChatAuthor::Agent {
        return Ok(ReplyDeliveryOutcome::DeferredToReconnect);
    }

    let Some(verifier) = ctx.verification else {
        return Ok(ReplyDeliveryOutcome::DeferredToReconnect);
    };
    let verified_email = verifier
        .verified_email(ctx.company.as_str(), ctx.connector, ctx.conversation)
        .await
        .map_err(|err| CompanyError(format!("verified email lookup failed: {err}")))?;
    let Some(recipient) = verified_email else {
        return Ok(ReplyDeliveryOutcome::DeferredToReconnect);
    };
    let Some(company) = admitted_company else {
        return Ok(ReplyDeliveryOutcome::DeferredToReconnect);
    };

    let company_display = company
        .home_config
        .get_str("company_name", &instrukt_core::config::Env::default())
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| company.name.as_str().to_owned());
    let mut variables = BTreeMap::new();
    variables.insert(
        "company_name".to_owned(),
        serde_json::Value::String(company_display),
    );
    variables.insert(
        "headline".to_owned(),
        serde_json::Value::String("New reply to your chat".to_owned()),
    );
    variables.insert(
        "message".to_owned(),
        serde_json::Value::String(msg.body.clone()),
    );
    let request = MailRequest {
        to: recipient,
        body: MailBody::Template {
            name: "notification".to_owned(),
            variables,
            subject_override: None,
        },
    };
    let mut mail_ctx = MailContext::new(ctx.meter, "website_chat_widget");
    if let Some(ca) = ctx.extra_root_ca_der {
        mail_ctx = mail_ctx.with_extra_root_ca_der(ca);
    }
    match mail::send(company, &request, &mail_ctx).await {
        Ok(_) => Ok(ReplyDeliveryOutcome::Emailed),
        Err(
            MailError::NotConfigured { .. }
            | MailError::ConfigWithheld { .. }
            | MailError::InvalidInput { .. }
            | MailError::TemplateNotFound { .. }
            | MailError::TemplateInvalid { .. }
            | MailError::TemplateRender { .. }
            | MailError::Rejected {
                transient: false, ..
            },
        ) => {
            tracing::warn!(
                event = "website_chat_late_reply_email_skipped",
                company = %ctx.company,
                connector = ctx.connector,
                conversation = ctx.conversation,
                "late-reply email failed closed (unconfigured or permanently rejected)"
            );
            Ok(ReplyDeliveryOutcome::DeferredToReconnect)
        }
        Err(transient) => Err(CompanyError(format!(
            "late-reply email delivery failed transiently: {transient}"
        ))),
    }
}
