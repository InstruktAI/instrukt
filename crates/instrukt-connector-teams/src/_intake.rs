//! Signed Bot Framework activity verification and translation into neutral
//! [`instrukt_connector::Incoming`] messages with bounded credential-free
//! [`ReplyReferenceEnvelope`] destinations.
//!
//! Public route identity ONLY (`tenant_id`, `app_id`, canonical registration):
//! the ingress verifier holds zero company credentials or secrets.

use std::sync::Arc;

use instrukt_connector::{
    Attachment, ConnectorError, Edit, Incoming, IngressRoute, MAX_REPLY_REFERENCE_BYTES,
    REPLY_REFERENCE_VERSION, ReplyReferenceEnvelope, RequestContext,
};
use instrukt_outside::Wait;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use teams_protocol::{
    ActivityAttachment, BotCredentials, BotTokenVerifier, ConnectorClient, ConversationShape,
    ProtocolError, VerifiedActivity, VerifiedMessageActivity, is_guid, validate_service_url,
    verify_activity,
};
use url::Url;

use crate::_declaration::TEAMS;
use crate::_outside::{TeamsEndpoint, take_call_wait, with_wait_scope};

const MEDIA_LOCATOR_PREFIX: &str = "teams-media:";
const HOSTED_LOCATOR_PREFIX: &str = "teams-hosted:";

/// Public route identity admitted by an ingress route (`ingress.conversations`).
/// Holds no company secrets or credentials; fields are private so every
/// instance carries validated GUIDs and a canonical registration binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamsRouteIdentity {
    tenant_id: String,
    app_id: String,
    registration: String,
}

impl TeamsRouteIdentity {
    /// Construct from a verified [`IngressRoute`], consuming the canonical
    /// registration supplied by `instrukt-core`.
    pub fn from_route(route: IngressRoute<'_>) -> Result<Self, IntakeError> {
        if route.kind != TEAMS {
            return Err(IntakeError::Malformed(
                "Teams verifier received non-Teams route kind".into(),
            ));
        }
        let tenant_id = route
            .registration
            .get("tenant_id")
            .map(|s| s.trim())
            .filter(|s| is_guid(s))
            .ok_or_else(|| IntakeError::Malformed("Teams route missing valid tenant_id".into()))?;
        let app_id = route
            .registration
            .get("app_id")
            .map(|s| s.trim())
            .filter(|s| is_guid(s))
            .ok_or_else(|| IntakeError::Malformed("Teams route missing valid app_id".into()))?;
        Ok(Self {
            tenant_id: tenant_id.to_owned(),
            app_id: app_id.to_owned(),
            registration: route.canonical_registration.to_owned(),
        })
    }

    pub fn tenant_id(&self) -> &str {
        &self.tenant_id
    }

    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    pub fn registration(&self) -> &str {
        &self.registration
    }
}

/// Closed conversation target serialized inside [`TeamsDestination`].
/// Every variant carries strictly the fields valid for that Teams scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TeamsTarget {
    Personal {
        chat_id: String,
    },
    GroupChat {
        chat_id: String,
    },
    Channel {
        team_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_aad_group_id: Option<String>,
        channel_id: String,
        thread_root_id: String,
    },
}

impl TeamsTarget {
    /// Canonical provider conversation identifier for Bot Connector calls.
    pub fn conversation_id(&self) -> String {
        match self {
            Self::Personal { chat_id } | Self::GroupChat { chat_id } => chat_id.clone(),
            Self::Channel {
                channel_id,
                thread_root_id,
                ..
            } => format!("{channel_id};messageid={thread_root_id}"),
        }
    }

    pub const fn is_personal(&self) -> bool {
        matches!(self, Self::Personal { .. })
    }
}

/// Credential-free verified Teams routing destination serialized inside
/// [`ReplyReferenceEnvelope::destination`]. Never contains bearer tokens,
/// download URLs, or raw Adaptive Cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamsDestination {
    pub service_url: String,
    #[serde(flatten)]
    pub target: TeamsTarget,
    pub reply_to_activity_id: String,
    pub bot_app_id: String,
    pub sender_aad_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    pub tenant_id: String,
}

/// Typed codec for credential-free Teams attachment locators persisted in
/// [`Attachment::locator`]. Shared by intake, discussion capture, and file
/// retrieval so locator formatting and parsing have one owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TeamsAttachmentLocator {
    ConnectorMedia {
        media_id: String,
    },
    ChannelHosted {
        team_guid: String,
        channel_id: String,
        root_id: String,
        reply_id: Option<String>,
        hosted_id: String,
    },
    DriveUrl(String),
}

impl TeamsAttachmentLocator {
    pub(crate) fn encode(&self) -> String {
        match self {
            Self::ConnectorMedia { media_id } => format!("{MEDIA_LOCATOR_PREFIX}{media_id}"),
            Self::ChannelHosted {
                team_guid,
                channel_id,
                root_id,
                reply_id,
                hosted_id,
            } => {
                let reply_part = reply_id.as_deref().unwrap_or("");
                format!(
                    "{HOSTED_LOCATOR_PREFIX}{team_guid}|{channel_id}|{root_id}|{reply_part}|{hosted_id}"
                )
            }
            Self::DriveUrl(url) => url.clone(),
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        if let Some(media_id) = raw.strip_prefix(MEDIA_LOCATOR_PREFIX) {
            return (!media_id.is_empty()).then(|| Self::ConnectorMedia {
                media_id: media_id.to_owned(),
            });
        }
        if let Some(spec) = raw.strip_prefix(HOSTED_LOCATOR_PREFIX) {
            let mut parts = spec.split('|');
            let team_guid = parts.next()?.to_owned();
            let channel_id = parts.next()?.to_owned();
            let root_id = parts.next()?.to_owned();
            let reply_raw = parts.next()?;
            let hosted_id = parts.next()?.to_owned();
            if parts.next().is_some()
                || team_guid.is_empty()
                || channel_id.is_empty()
                || root_id.is_empty()
                || hosted_id.is_empty()
            {
                return None;
            }
            let reply_id = (!reply_raw.is_empty()).then(|| reply_raw.to_owned());
            return Some(Self::ChannelHosted {
                team_guid,
                channel_id,
                root_id,
                reply_id,
                hosted_id,
            });
        }
        Some(Self::DriveUrl(raw.to_owned()))
    }
}

/// Result of verifying and translating one inbound Bot Framework HTTP delivery.
#[derive(Debug, Clone)]
pub enum IntakeOutcome {
    /// Verified new user message addressed to this bot, or a user's edit of a
    /// message, addressed or not ([`Incoming::edit`]).
    Message(Box<Incoming>),
    /// Authenticated Teams activity that does not start a turn (service
    /// notice, self-post, unmentioned new shared message, lookalike text, or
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
    verifier: BotTokenVerifier,
    clock: teams_protocol::Clock,
}

impl TeamsIngressVerifier {
    /// Create a verifier whose outside calls are metered under `endpoint`'s
    /// caller (for example `"ingress.teams"`).
    pub fn new(endpoint: &TeamsEndpoint) -> Result<Self, ConnectorError> {
        let transport = endpoint.transport("receiver")?;
        let clock = endpoint.protocol_clock();
        let verifier = BotTokenVerifier::new(Arc::clone(&transport) as _, Arc::clone(&clock));
        Ok(Self { verifier, clock })
    }

    /// Verify the inbound Bot Framework `Authorization` bearer token and JSON
    /// activity body strictly against the route's public `TeamsRouteIdentity`,
    /// translating verified addressed user messages, and edits of any user
    /// message, into neutral [`Incoming`].
    pub async fn verify_and_translate(
        &self,
        route: &TeamsRouteIdentity,
        connector_key: &str,
        authorization: Option<&str>,
        body: &[u8],
    ) -> Result<IntakeOutcome, IntakeError> {
        with_wait_scope(async move {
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
                .verify_bearer(auth_header, route.app_id(), &service_url)
                .await
                .map_err(map_intake_protocol_error)?;

            let now = (self.clock)();
            let verified = verify_activity(
                body,
                &verified_token,
                route.tenant_id(),
                route.app_id(),
                now,
            )
            .map_err(map_intake_protocol_error)?;

            match verified {
                VerifiedActivity::Ignored(reason) => Ok(IntakeOutcome::Ignored { reason }),
                VerifiedActivity::Message(msg) => {
                    // Personal chat accepts without mention; group chat and channel
                    // strictly require the verified bot mention entity.
                    let addressed = msg.bot_mentioned()
                        || matches!(msg.conversation(), ConversationShape::Personal { .. });
                    if !addressed && !msg.edited() {
                        return Ok(IntakeOutcome::Ignored {
                            reason: "shared Teams message without matching bot mention entity",
                        });
                    }
                    let incoming = translate(route, connector_key, &msg, addressed)?;
                    Ok(IntakeOutcome::Message(Box::new(incoming)))
                }
            }
        })
        .await
    }
}

/// Derive the canonical, stable provider conversation identifier for a verified
/// Teams message, excluding mutable regional `serviceUrl` values.
///
/// - Personal chat: `<chat_id>`
/// - Group chat: `<chat_id>`
/// - Channel thread: `<channel_id>;messageid=<root_message_id>`
pub fn canonical_provider_conversation(msg: &VerifiedMessageActivity) -> (String, Option<String>) {
    match msg.conversation() {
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

/// When Teams message `id` was written: Teams names a message by its creation
/// time in Unix milliseconds. `None` for an id of another form.
pub(crate) fn message_time(id: &str) -> Option<Timestamp> {
    Timestamp::from_millisecond(id.parse().ok()?).ok()
}

/// Translate a verified Teams message into neutral [`Incoming`] with
/// a bounded credential-free [`ReplyReferenceEnvelope`]. Discards raw cards,
/// download URLs, and credentials, and what an edit that is not `addressed`
/// says.
fn translate(
    route: &TeamsRouteIdentity,
    connector_key: &str,
    msg: &VerifiedMessageActivity,
    addressed: bool,
) -> Result<Incoming, IntakeError> {
    let (conversation, thread) = canonical_provider_conversation(msg);
    let target = match msg.conversation() {
        ConversationShape::Personal { chat_id } => TeamsTarget::Personal {
            chat_id: chat_id.clone(),
        },
        ConversationShape::GroupChat { chat_id } => TeamsTarget::GroupChat {
            chat_id: chat_id.clone(),
        },
        ConversationShape::Channel {
            team_id,
            team_aad_group_id,
            channel_id,
            root_message_id,
        } => TeamsTarget::Channel {
            team_id: team_id.clone(),
            team_aad_group_id: team_aad_group_id.clone(),
            channel_id: channel_id.clone(),
            thread_root_id: root_message_id.clone(),
        },
    };
    let is_direct = target.is_personal();
    let destination = TeamsDestination {
        service_url: msg.service_url().as_str().to_owned(),
        target,
        reply_to_activity_id: msg.id().to_owned(),
        bot_app_id: msg.bot_app_id().to_owned(),
        sender_aad_id: msg.sender().aad_object_id.clone(),
        sender_name: msg.sender().name.clone(),
        tenant_id: msg.tenant_id().to_owned(),
    };
    let destination_json = serde_json::to_string(&destination)
        .map_err(|_| IntakeError::Malformed("cannot encode Teams reply destination".into()))?;
    let envelope = ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: route.registration().to_owned(),
        conversation: conversation.clone(),
        activity_at: msg.timestamp(),
        destination: destination_json,
    };
    let reply_reference = serde_json::to_string(&envelope)
        .map_err(|_| IntakeError::Malformed("cannot encode reply reference envelope".into()))?;
    if reply_reference.len() > MAX_REPLY_REFERENCE_BYTES {
        return Err(IntakeError::Malformed(
            "reply reference envelope exceeds maximum permitted size".into(),
        ));
    }

    let edit = msg.edited().then(|| Edit {
        at: msg.timestamp(),
        addressed,
    });
    let written_at = match edit {
        Some(edit) => message_time(msg.id())
            .filter(|written| *written <= edit.at)
            .unwrap_or(edit.at),
        None => msg.timestamp(),
    };
    let (text, attachments) = if addressed {
        (
            msg.text().to_owned(),
            translate_attachments(msg.attachments()),
        )
    } else {
        (String::new(), Vec::new())
    };

    Ok(Incoming {
        connector: connector_key.to_owned(),
        conversation,
        thread,
        message: msg.id().to_owned(),
        sender: msg.sender().aad_object_id.clone(),
        sender_display: None,
        text,
        written_at,
        is_direct,
        attachments,
        registration: Some(route.registration().to_owned()),
        reply_reference: Some(reply_reference),
        edit,
        channel: None,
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
                let safe_locator = file
                    .content_url
                    .as_ref()
                    .and_then(credential_free_https_url)
                    .map(|url| TeamsAttachmentLocator::DriveUrl(url).encode());
                Attachment {
                    id: file.unique_id.clone(),
                    name: file.name.clone(),
                    media_type,
                    size: None,
                    locator: safe_locator,
                }
            }
            ActivityAttachment::ConnectorMedia(media) => Attachment {
                id: media.id.clone(),
                name: media.name.clone(),
                media_type: media.content_type.clone(),
                size: None,
                locator: Some(
                    TeamsAttachmentLocator::ConnectorMedia {
                        media_id: media.id.clone(),
                    }
                    .encode(),
                ),
            },
        })
        .collect()
}

pub(crate) fn credential_free_https_url(parsed: &Url) -> Option<String> {
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("https://{host}:{port}{}", parsed.path()),
        None => format!("https://{host}{}", parsed.path()),
    })
}

pub(crate) fn credential_free_https_str(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    credential_free_https_url(&parsed)
}

pub(crate) fn media_type_from_extension(ext: Option<&str>, name: &str) -> String {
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

fn map_intake_protocol_error(error: ProtocolError) -> IntakeError {
    let wait = take_call_wait();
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

/// Resolve a Teams channel's Entra group GUID (`aadGroupId`) from the verified
/// destination when already present, or via `GET /v3/teams/{teamId}`.
pub(crate) async fn resolve_team_aad_group_id(
    connector: &ConnectorClient,
    creds: &BotCredentials,
    service_url: &Url,
    team_id: &str,
    team_aad_group_id: Option<&str>,
) -> Result<String, ProtocolError> {
    if let Some(aad_id) = team_aad_group_id
        && is_guid(aad_id)
    {
        return Ok(aad_id.to_owned());
    }
    let details = connector
        .get_team_details(creds, service_url, team_id)
        .await?;
    if !is_guid(&details.aad_group_id) {
        return Err(ProtocolError::Decode {
            operation: "connector.team_details",
        });
    }
    Ok(details.aad_group_id)
}

/// The registration a request must be made under.
pub(crate) fn check_registration(
    expected_registration: &str,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    let registration = context.registration.ok_or_else(|| {
        ConnectorError::new("Teams request is missing verified registration binding")
    })?;
    if registration != expected_registration {
        return Err(ConnectorError::new(
            "Teams request registration does not match open connector registration",
        ));
    }
    Ok(())
}

/// Parse a [`ReplyReferenceEnvelope`] and validate everything about it that
/// does not depend on its inner destination.
pub(crate) fn verified_envelope(
    expected_registration: &str,
    expected_provider_conversation: Option<&str>,
    context: RequestContext<'_>,
) -> Result<ReplyReferenceEnvelope, ConnectorError> {
    check_registration(expected_registration, context)?;
    let raw_ref = context.reply_reference.ok_or_else(|| {
        ConnectorError::new("Teams request is missing verified reply reference destination")
    })?;
    if raw_ref.len() > MAX_REPLY_REFERENCE_BYTES {
        return Err(ConnectorError::new(
            "Teams reply reference exceeds maximum permitted size",
        ));
    }
    let envelope: ReplyReferenceEnvelope = serde_json::from_str(raw_ref)
        .map_err(|_| ConnectorError::new("malformed Teams reply reference envelope"))?;
    let expected_conv = expected_provider_conversation.unwrap_or(&envelope.conversation);
    envelope
        .validate(expected_registration, expected_conv)
        .map_err(ConnectorError::new)?;
    Ok(envelope)
}

/// What a destination inside an envelope says about itself.
pub(crate) struct DestinationClaims<'a> {
    pub tenant_id: &'a str,
    pub bot_app_id: &'a str,
    pub conversation: &'a str,
    pub service_url: &'a str,
}

/// Check a destination's claims against the open connector and its envelope,
/// returning the validated service URL.
pub(crate) fn check_destination(
    envelope: &ReplyReferenceEnvelope,
    expected_tenant_id: &str,
    expected_app_id: &str,
    claims: DestinationClaims<'_>,
) -> Result<Url, ConnectorError> {
    if !claims.tenant_id.eq_ignore_ascii_case(expected_tenant_id) {
        return Err(ConnectorError::new(
            "Teams destination tenant does not match open connector tenant",
        ));
    }
    if !teams_protocol::matches_bot_id(claims.bot_app_id, expected_app_id) {
        return Err(ConnectorError::new(
            "Teams destination bot identity does not match open connector app",
        ));
    }
    if claims.conversation != envelope.conversation {
        return Err(ConnectorError::new(
            "Teams destination conversation does not match envelope conversation",
        ));
    }
    validate_service_url(claims.service_url).map_err(|err| ConnectorError::new(err.to_string()))
}

/// Parse and validate a [`ReplyReferenceEnvelope`] and its inner
/// [`TeamsDestination`] against expected registration, tenant, app, and
/// optional expected provider conversation ID before any provider call.
pub(crate) fn parse_verified_envelope(
    expected_registration: &str,
    expected_tenant_id: &str,
    expected_app_id: &str,
    expected_provider_conversation: Option<&str>,
    context: RequestContext<'_>,
) -> Result<(ReplyReferenceEnvelope, TeamsDestination, Url), ConnectorError> {
    let envelope = verified_envelope(
        expected_registration,
        expected_provider_conversation,
        context,
    )?;
    let dest: TeamsDestination = serde_json::from_str(&envelope.destination)
        .map_err(|_| ConnectorError::new("malformed Teams destination payload"))?;
    let service_url = check_destination(
        &envelope,
        expected_tenant_id,
        expected_app_id,
        DestinationClaims {
            tenant_id: &dest.tenant_id,
            bot_app_id: &dest.bot_app_id,
            conversation: &dest.target.conversation_id(),
            service_url: &dest.service_url,
        },
    )?;
    Ok((envelope, dest, service_url))
}

/// Parse and validate a [`ReplyReferenceEnvelope`] bound to a specific
/// `expected_provider_conversation`.
pub(crate) fn parse_verified_destination(
    expected_registration: &str,
    expected_tenant_id: &str,
    expected_app_id: &str,
    expected_provider_conversation: &str,
    context: RequestContext<'_>,
) -> Result<(ReplyReferenceEnvelope, TeamsDestination, Url), ConnectorError> {
    parse_verified_envelope(
        expected_registration,
        expected_tenant_id,
        expected_app_id,
        Some(expected_provider_conversation),
        context,
    )
}
