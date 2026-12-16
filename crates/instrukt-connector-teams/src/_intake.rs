//! Signed Bot Framework activity verification and translation into neutral
//! [`instrukt_connector::Incoming`] messages with bounded credential-free
//! [`ReplyReferenceEnvelope`] destinations.
//!
//! Public route identity ONLY (`tenant_id`, `app_id`, canonical registration):
//! the ingress verifier holds zero company credentials or secrets.

use std::collections::BTreeMap;
use std::sync::Arc;

use instrukt_connector::{
    Attachment, Incoming, MAX_REPLY_REFERENCE_BYTES, REPLY_REFERENCE_VERSION,
    ReplyReferenceEnvelope,
};
use instrukt_outside::Wait;
use serde::{Deserialize, Serialize};
use teams_protocol::{
    ActivityAttachment, BotTokenVerifier, ConversationShape, ProtocolError, VerifiedActivity,
    VerifiedMessageActivity, validate_service_url, verify_activity,
};
use url::Url;

use crate::_declaration::TEAMS;
use crate::_outside::{OutsideTransport, TeamsEndpoint};

/// Public route identity admitted by an ingress route (`ingress.conversations`).
/// Holds no company secrets or credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamsRouteIdentity {
    pub tenant_id: String,
    pub app_id: String,
    pub registration: String,
}

impl TeamsRouteIdentity {
    /// Construct from public `tenant_id` and `app_id` using the same canonical
    /// registration format as `instrukt_core::config::canonical_registration`.
    pub fn new(tenant_id: impl Into<String>, app_id: impl Into<String>) -> Self {
        let tenant_id = tenant_id.into();
        let app_id = app_id.into();
        let registration = canonical_teams_registration(&tenant_id, &app_id);
        Self {
            tenant_id,
            app_id,
            registration,
        }
    }
}

/// Canonical registration identity for a Teams connector matching
/// `instrukt_core::config::canonical_registration` (`<len>:<kind>|<len>:<field>=<len>:<value>...`
/// sorted by field name).
pub fn canonical_teams_registration(tenant_id: &str, app_id: &str) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("app_id", app_id);
    fields.insert("tenant_id", tenant_id);
    let mut out = format!("{}:{TEAMS}", TEAMS.len());
    for (field, value) in fields {
        out.push('|');
        out.push_str(&field.len().to_string());
        out.push(':');
        out.push_str(field);
        out.push('=');
        out.push_str(&value.len().to_string());
        out.push(':');
        out.push_str(value);
    }
    out
}

/// Serializable conversation scope persisted inside [`TeamsDestination`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamsConversationKind {
    Personal,
    GroupChat,
    Channel,
}

/// Credential-free verified Teams routing destination serialized inside
/// [`ReplyReferenceEnvelope::destination`]. Never contains bearer tokens,
/// download URLs, or raw Adaptive Cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamsDestination {
    pub service_url: String,
    pub kind: TeamsConversationKind,
    pub conversation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_aad_group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root_id: Option<String>,
    pub reply_to_activity_id: String,
    pub bot_app_id: String,
    pub sender_aad_id: String,
    pub tenant_id: String,
}

/// Result of verifying and translating one inbound Bot Framework HTTP delivery.
#[derive(Debug, Clone)]
pub enum IntakeOutcome {
    /// Verified new user message addressed to this bot.
    Addressed(Box<Incoming>),
    /// Authenticated Teams activity that does not start a turn (service
    /// notice, edit, self-post, unmentioned shared message, lookalike text, or
    /// mention of another participant). Respond HTTP 200 without publishing.
    Ignored { reason: &'static str },
}

/// Failure while verifying an inbound Teams HTTP delivery.
#[derive(Debug, thiserror::Error)]
pub enum IntakeError {
    /// Missing, invalid, expired, or unendorsed JWT, or tenant/bot mismatch.
    #[error("{0}")]
    Unauthorized(String),
    /// Malformed JSON, invalid serviceUrl, stale timestamp, or inconsistent parentage.
    #[error("{0}")]
    Malformed(String),
    /// Transient signing-key discovery or outside-gate unavailability.
    #[error("{cause}")]
    Unavailable { cause: String, wait: Option<Wait> },
}

/// Process-scoped Teams Bot Connector ingress verifier sharing signing-key
/// discovery and coalesced refresh across routes with zero company secrets.
pub struct TeamsIngressVerifier {
    transport: Arc<OutsideTransport>,
    verifier: BotTokenVerifier,
    clock: teams_protocol::Clock,
}

impl TeamsIngressVerifier {
    /// Create a verifier whose outside calls are metered under `endpoint`'s
    /// caller (for example `"ingress.teams"`).
    pub fn new(endpoint: &TeamsEndpoint) -> Result<Self, instrukt_connector::ConnectorError> {
        let transport = endpoint.transport("receiver")?;
        let clock = endpoint.protocol_clock();
        let verifier = BotTokenVerifier::new(Arc::clone(&transport) as _, Arc::clone(&clock));
        Ok(Self {
            transport,
            verifier,
            clock,
        })
    }

    /// Verify the inbound Bot Framework `Authorization` bearer token and JSON
    /// activity body strictly against the route's public `TeamsRouteIdentity`,
    /// translating verified addressed user messages into neutral [`Incoming`].
    pub async fn verify_and_translate(
        &self,
        route: &TeamsRouteIdentity,
        connector_key: &str,
        authorization: Option<&str>,
        body: &[u8],
    ) -> Result<IntakeOutcome, IntakeError> {
        let auth_header = authorization
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .ok_or_else(|| IntakeError::Unauthorized("missing Authorization header".into()))?;

        let raw_activity: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| IntakeError::Malformed("malformed Teams activity JSON".into()))?;

        // Extract and validate the claimed serviceUrl before JWT verification
        // so the token's `serviceurl` claim is bound to a permitted HTTPS origin.
        let raw_service_url = raw_activity
            .get("serviceUrl")
            .and_then(|v| v.as_str())
            .ok_or_else(|| IntakeError::Malformed("activity missing serviceUrl".into()))?;
        let service_url = validate_service_url(raw_service_url)
            .map_err(|err| IntakeError::Malformed(err.to_string()))?;

        // Verify the Bot Connector JWT (discovery, approved JWKS origin, unique
        // kid, RS256, issuer, exact app_id aud, nbf/exp, msteams endorsement,
        // and matching serviceUrl claim).
        let verified_token = self
            .verifier
            .verify_bearer(auth_header, &route.app_id, &service_url)
            .await
            .map_err(|err| map_intake_protocol_error(err, &self.transport))?;

        let now = (self.clock)();
        let verified = verify_activity(body, &verified_token, &route.tenant_id, &route.app_id, now)
            .map_err(|err| map_intake_protocol_error(err, &self.transport))?;

        match verified {
            VerifiedActivity::Ignored(reason) => Ok(IntakeOutcome::Ignored { reason }),
            VerifiedActivity::Message(msg) => {
                // Personal chat accepts without mention; group chat and channel
                // strictly require the verified bot mention entity.
                let is_personal = matches!(msg.conversation, ConversationShape::Personal { .. });
                if !is_personal && !msg.bot_mentioned {
                    return Ok(IntakeOutcome::Ignored {
                        reason: "shared Teams message without matching bot mention entity",
                    });
                }
                let incoming = translate_addressed(route, connector_key, &msg)?;
                Ok(IntakeOutcome::Addressed(Box::new(incoming)))
            }
        }
    }
}

/// Derive the canonical, stable provider conversation identifier for a verified
/// Teams message, excluding mutable regional `serviceUrl` values.
///
/// - Personal chat: `<chat_id>`
/// - Group chat: `<chat_id>`
/// - Channel thread: `<channel_id>;messageid=<root_message_id>`
pub fn canonical_provider_conversation(msg: &VerifiedMessageActivity) -> (String, Option<String>) {
    match &msg.conversation {
        ConversationShape::Personal { chat_id } | ConversationShape::GroupChat { chat_id } => {
            (chat_id.clone(), None)
        }
        ConversationShape::Channel {
            channel_id,
            root_message_id,
            ..
        } => (
            format!("{channel_id};messageid={root_message_id}"),
            Some(root_message_id.clone()),
        ),
    }
}

/// Translate a verified addressed Teams message into neutral [`Incoming`] with
/// a bounded credential-free [`ReplyReferenceEnvelope`]. Discards raw cards,
/// download URLs, and credentials.
pub(crate) fn translate_addressed(
    route: &TeamsRouteIdentity,
    connector_key: &str,
    msg: &VerifiedMessageActivity,
) -> Result<Incoming, IntakeError> {
    let (conversation, thread) = canonical_provider_conversation(msg);
    let (kind, conversation_id, channel_id, team_id, team_aad_group_id, thread_root_id) =
        match &msg.conversation {
            ConversationShape::Personal { chat_id } => (
                TeamsConversationKind::Personal,
                chat_id.clone(),
                None,
                None,
                None,
                None,
            ),
            ConversationShape::GroupChat { chat_id } => (
                TeamsConversationKind::GroupChat,
                chat_id.clone(),
                None,
                None,
                None,
                None,
            ),
            ConversationShape::Channel {
                team_id,
                team_aad_group_id,
                channel_id,
                root_message_id,
            } => (
                TeamsConversationKind::Channel,
                conversation.clone(),
                Some(channel_id.clone()),
                Some(team_id.clone()),
                team_aad_group_id.clone(),
                Some(root_message_id.clone()),
            ),
        };
    let destination = TeamsDestination {
        service_url: msg.service_url.as_str().to_owned(),
        kind,
        conversation_id,
        channel_id,
        team_id,
        team_aad_group_id,
        thread_root_id,
        reply_to_activity_id: msg.id.clone(),
        bot_app_id: msg.bot_app_id.clone(),
        sender_aad_id: msg.sender.aad_object_id.clone(),
        tenant_id: msg.tenant_id.clone(),
    };
    let destination_json = serde_json::to_string(&destination)
        .map_err(|_| IntakeError::Malformed("cannot encode Teams reply destination".into()))?;
    let envelope = ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: route.registration.clone(),
        conversation: conversation.clone(),
        activity_at: msg.timestamp,
        destination: destination_json,
    };
    let reply_reference = serde_json::to_string(&envelope)
        .map_err(|_| IntakeError::Malformed("cannot encode reply reference envelope".into()))?;
    if reply_reference.len() > MAX_REPLY_REFERENCE_BYTES {
        return Err(IntakeError::Malformed(
            "reply reference envelope exceeds maximum permitted size".into(),
        ));
    }

    let attachments = translate_attachments(&msg.attachments);

    Ok(Incoming {
        connector: connector_key.to_owned(),
        conversation,
        thread,
        message: msg.id.clone(),
        sender: msg.sender.aad_object_id.clone(),
        text: msg.text.clone(),
        written_at: msg.timestamp,
        is_direct: kind == TeamsConversationKind::Personal,
        attachments,
        registration: Some(route.registration.clone()),
        reply_reference: Some(reply_reference),
    })
}

/// Convert notification attachments into credential-free neutral [`Attachment`]
/// records (no raw Adaptive Cards, no `downloadUrl`, no query credentials).
fn translate_attachments(raw: &[ActivityAttachment]) -> Vec<Attachment> {
    raw.iter()
        .map(|att| match att {
            ActivityAttachment::PersonalFile(file) => {
                let media_type = media_type_from_extension(file.file_type.as_deref(), &file.name);
                // Keep only credential-free scheme://host/path for personal
                // path fallback (never query strings, fragments, or downloadUrl).
                let safe_locator = file.content_url.as_ref().and_then(credential_free_locator);
                Attachment {
                    id: file.unique_id.clone(),
                    name: file.name.clone(),
                    media_type,
                    size: None,
                    locator: safe_locator,
                }
            }
            ActivityAttachment::ConnectorMedia(media) => {
                // Store only the verified Connector media attachment id
                // (never arbitrary external URLs).
                Attachment {
                    id: media.id.clone(),
                    name: media.name.clone(),
                    media_type: media.content_type.clone(),
                    size: None,
                    locator: Some(format!("teams-media:{}", media.id)),
                }
            }
        })
        .collect()
}

fn credential_free_locator(parsed: &Url) -> Option<String> {
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("https://{host}:{port}{}", parsed.path()),
        None => format!("https://{host}{}", parsed.path()),
    })
}

fn media_type_from_extension(ext: Option<&str>, name: &str) -> String {
    let candidate = ext
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .or_else(|| name.rsplit_once('.').map(|(_, e)| e));
    match candidate
        .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
        .as_deref()
    {
        Some("pdf") => "application/pdf",
        Some("txt" | "log" | "md") => "text/plain",
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("m4a" | "mp4a") => "audio/mp4",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("webm") => "audio/webm",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
    .to_owned()
}

fn map_intake_protocol_error(error: ProtocolError, transport: &OutsideTransport) -> IntakeError {
    let wait = transport.take_last_wait();
    match error {
        ProtocolError::AuthFailed(msg) => IntakeError::Unauthorized(msg.to_owned()),
        ProtocolError::Forbidden { .. } => IntakeError::Unauthorized(error.to_string()),
        ProtocolError::InvalidInput(msg)
        | ProtocolError::InvalidConfig(msg)
        | ProtocolError::UntrustedOrigin(msg) => IntakeError::Malformed(msg.to_owned()),
        other => IntakeError::Unavailable {
            cause: other.to_string(),
            wait,
        },
    }
}

/// Parse and validate a [`ReplyReferenceEnvelope`] and its inner
/// [`TeamsDestination`] against expected registration, tenant, app, and
/// provider conversation ID before any provider call.
pub(crate) fn parse_verified_destination(
    expected_registration: &str,
    expected_tenant_id: &str,
    expected_app_id: &str,
    expected_provider_conversation: &str,
    context: instrukt_connector::RequestContext<'_>,
) -> Result<(ReplyReferenceEnvelope, TeamsDestination, Url), instrukt_connector::ConnectorError> {
    let reg = context.registration.ok_or_else(|| {
        instrukt_connector::ConnectorError::new(
            "Teams request is missing verified registration binding",
        )
    })?;
    if reg != expected_registration {
        return Err(instrukt_connector::ConnectorError::new(
            "Teams request registration does not match open connector registration",
        ));
    }
    let raw_ref = context.reply_reference.ok_or_else(|| {
        instrukt_connector::ConnectorError::new(
            "Teams request is missing verified reply reference destination",
        )
    })?;
    if raw_ref.len() > MAX_REPLY_REFERENCE_BYTES {
        return Err(instrukt_connector::ConnectorError::new(
            "Teams reply reference exceeds maximum permitted size",
        ));
    }
    let envelope: ReplyReferenceEnvelope = serde_json::from_str(raw_ref).map_err(|_| {
        instrukt_connector::ConnectorError::new("malformed Teams reply reference envelope")
    })?;
    envelope
        .validate(expected_registration, expected_provider_conversation)
        .map_err(instrukt_connector::ConnectorError::new)?;
    let dest: TeamsDestination = serde_json::from_str(&envelope.destination).map_err(|_| {
        instrukt_connector::ConnectorError::new("malformed Teams destination payload")
    })?;
    if !dest.tenant_id.eq_ignore_ascii_case(expected_tenant_id) {
        return Err(instrukt_connector::ConnectorError::new(
            "Teams destination tenant does not match open connector tenant",
        ));
    }
    if !teams_protocol::matches_bot_id(&dest.bot_app_id, expected_app_id) {
        return Err(instrukt_connector::ConnectorError::new(
            "Teams destination bot identity does not match open connector app",
        ));
    }
    let service_url = validate_service_url(&dest.service_url)
        .map_err(|err| instrukt_connector::ConnectorError::new(err.to_string()))?;
    Ok((envelope, dest, service_url))
}
