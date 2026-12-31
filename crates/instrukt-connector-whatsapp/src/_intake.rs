//! Meta WhatsApp Business Cloud API webhook intake:
//! - Bodyless `GET` subscription verification handshake (`hub.mode=subscribe`,
//!   `hub.verify_token`, `hub.challenge`) with constant-time token comparison
//!   and strict duplicate/unknown-parameter rejection.
//! - `POST` raw-body `X-Hub-Signature-256` HMAC-SHA256 verification (current
//!   and optional previous `app_secret`) strictly before JSON parsing.
//! - Strict `metadata.phone_number_id` matching across the entire payload
//!   before accepting any message in a batch.
//! - Clean ignoring of `statuses`, reactions, system notices, and `group_id`
//!   messages; 1:1 customer chat translation with credential-free attachment
//!   locators and `ReplyReferenceEnvelope` bindings.

use std::collections::BTreeMap;

use hmac::{Hmac, KeyInit, Mac};
use instrukt_connector::{
    Attachment, Incoming, IngressOutcome, IngressRoute, IngressSecrets, IngressVerifyError,
    MAX_REPLY_REFERENCE_BYTES, REPLY_REFERENCE_VERSION, ReplyReferenceEnvelope, RequestContext,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::_declaration::{is_valid_media_id, is_valid_phone_number_id, is_valid_wa_id};

type HmacSha256 = Hmac<Sha256>;

/// Maximum length of Meta's `hub.challenge` echoed on a verified `GET` handshake.
const MAX_CHALLENGE_BYTES: usize = 256;

/// Verified credential-free WhatsApp destination payload stored inside
/// `ReplyReferenceEnvelope::destination`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhatsAppDestination {
    pub wa_id: String,
    pub phone_number_id: String,
}

/// Validate a WhatsApp `ReplyReferenceEnvelope` from `RequestContext` against
/// the connector's active registration, phone number ID, and target
/// conversation (`wa_id`).
pub(crate) fn parse_verified_destination(
    expected_registration: &str,
    expected_phone_number_id: &str,
    expected_conversation: &str,
    context: RequestContext<'_>,
) -> Result<WhatsAppDestination, String> {
    if let Some(ctx_reg) = context.registration
        && ctx_reg != expected_registration
    {
        return Err("request registration does not match active WhatsApp registration".into());
    }
    let raw = context
        .reply_reference
        .ok_or_else(|| "missing verified WhatsApp reply reference".to_owned())?;
    if raw.len() > MAX_REPLY_REFERENCE_BYTES {
        return Err("WhatsApp reply reference exceeds maximum permitted size".into());
    }
    let envelope: ReplyReferenceEnvelope = serde_json::from_str(raw)
        .map_err(|_| "malformed WhatsApp reply reference envelope".to_owned())?;
    envelope
        .validate(expected_registration, expected_conversation)
        .map_err(str::to_owned)?;
    let dest: WhatsAppDestination = serde_json::from_str(&envelope.destination)
        .map_err(|_| "malformed WhatsApp reply destination".to_owned())?;
    if dest.phone_number_id != expected_phone_number_id {
        return Err("reply destination phone_number_id does not match active connector".into());
    }
    if dest.wa_id != expected_conversation || !is_valid_wa_id(&dest.wa_id) {
        return Err("reply destination wa_id does not match target conversation".into());
    }
    Ok(dest)
}

/// Verify Meta's `GET` webhook subscription handshake query string strictly
/// against `secrets.get("verify_token")`. Never echoes secrets or invalid
/// challenges in error messages.
pub(crate) fn verify_handshake(
    secrets: &IngressSecrets,
    query: &str,
) -> Result<IngressOutcome, IngressVerifyError> {
    let expected_token = secrets.get("verify_token").ok_or_else(|| {
        IngressVerifyError::Unauthorized("missing verify_token secret for route".into())
    })?;
    if expected_token.is_empty() {
        return Err(IngressVerifyError::Unauthorized(
            "empty verify_token secret for route".into(),
        ));
    }

    let mut mode: Option<String> = None;
    let mut token: Option<String> = None;
    let mut challenge: Option<String> = None;

    for (key, value) in form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "hub.mode" => {
                if mode.replace(value.into_owned()).is_some() {
                    return Err(IngressVerifyError::Malformed(
                        "duplicate hub.mode parameter".into(),
                    ));
                }
            }
            "hub.verify_token" => {
                if token.replace(value.into_owned()).is_some() {
                    return Err(IngressVerifyError::Malformed(
                        "duplicate hub.verify_token parameter".into(),
                    ));
                }
            }
            "hub.challenge" => {
                if challenge.replace(value.into_owned()).is_some() {
                    return Err(IngressVerifyError::Malformed(
                        "duplicate hub.challenge parameter".into(),
                    ));
                }
            }
            _ => {
                return Err(IngressVerifyError::Malformed(
                    "unexpected query parameter on webhook handshake".into(),
                ));
            }
        }
    }

    let Some(mode) = mode else {
        return Err(IngressVerifyError::Malformed(
            "missing hub.mode parameter".into(),
        ));
    };
    let Some(provided_token) = token else {
        return Err(IngressVerifyError::Unauthorized(
            "missing hub.verify_token parameter".into(),
        ));
    };
    let Some(challenge) = challenge else {
        return Err(IngressVerifyError::Malformed(
            "missing hub.challenge parameter".into(),
        ));
    };

    if mode != "subscribe" {
        return Err(IngressVerifyError::Malformed(
            "unsupported hub.mode value".into(),
        ));
    }
    if challenge.is_empty()
        || challenge.len() > MAX_CHALLENGE_BYTES
        || challenge.chars().any(char::is_control)
    {
        return Err(IngressVerifyError::Malformed(
            "invalid hub.challenge value".into(),
        ));
    }

    let matched: bool = provided_token
        .as_bytes()
        .ct_eq(expected_token.as_bytes())
        .into();
    if !matched {
        return Err(IngressVerifyError::Unauthorized(
            "webhook verify token mismatch".into(),
        ));
    }

    Ok(IngressOutcome::Challenge(challenge))
}

/// Verify Meta's `X-Hub-Signature-256` header over exact raw request bytes
/// before parsing JSON, then scope every change to `route`'s `phone_number_id`
/// and translate 0..N inbound customer messages.
pub(crate) fn verify_delivery(
    route: IngressRoute<'_>,
    secrets: &IngressSecrets,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<IngressOutcome, IngressVerifyError> {
    let expected_phone_number_id = route
        .registration
        .get("phone_number_id")
        .map(String::as_str)
        .filter(|id| is_valid_phone_number_id(id))
        .ok_or_else(|| {
            IngressVerifyError::Malformed(
                "WhatsApp route is missing a valid numeric `phone_number_id`".into(),
            )
        })?;

    verify_hmac_signature(secrets, headers, body)?;

    let payload: WebhookPayload = serde_json::from_slice(body)
        .map_err(|_| IngressVerifyError::Malformed("malformed WhatsApp webhook JSON".into()))?;
    if payload.object != "whatsapp_business_account" {
        return Err(IngressVerifyError::Malformed(
            "unexpected Meta webhook object type".into(),
        ));
    }

    let mut messages = Vec::new();
    for entry in payload.entry {
        for change in entry.changes {
            if change.field != "messages" {
                continue;
            }
            let Some(value) = change.value else {
                continue;
            };
            let actual_phone_id = value
                .metadata
                .as_ref()
                .and_then(|m| m.phone_number_id.as_deref())
                .unwrap_or_default();
            if actual_phone_id != expected_phone_number_id {
                return Err(IngressVerifyError::Unauthorized(
                    "webhook payload phone_number_id does not match declared route".into(),
                ));
            }

            let mut contact_names: BTreeMap<String, String> = BTreeMap::new();
            for contact in value.contacts {
                if let Some(wa_id) = contact.wa_id.filter(|id| is_valid_wa_id(id))
                    && let Some(name) = contact
                        .profile
                        .and_then(|p| p.name)
                        .map(|n| sanitize_display_name(&n))
                        .filter(|n| !n.is_empty())
                {
                    contact_names.insert(wa_id, name);
                }
            }

            for msg in value.messages {
                // 1:1 customer chats only — ignore group-addressed deliveries.
                if msg.group_id.is_some() {
                    continue;
                }
                if let Some(incoming) =
                    translate_message(route, expected_phone_number_id, &contact_names, msg)?
                {
                    messages.push(incoming);
                }
            }
        }
    }

    if messages.is_empty() {
        Ok(IngressOutcome::Ignored)
    } else {
        Ok(IngressOutcome::Messages(messages))
    }
}

fn verify_hmac_signature(
    secrets: &IngressSecrets,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<(), IngressVerifyError> {
    let app_secret = secrets
        .get("app_secret")
        .ok_or_else(|| IngressVerifyError::Unauthorized("missing app_secret for route".into()))?;
    if app_secret.is_empty() {
        return Err(IngressVerifyError::Unauthorized(
            "empty app_secret for route".into(),
        ));
    }

    let mut signature_header: Option<&str> = None;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("x-hub-signature-256") {
            if signature_header.is_some() {
                return Err(IngressVerifyError::Unauthorized(
                    "duplicate X-Hub-Signature-256 header".into(),
                ));
            }
            signature_header = Some(value.as_str());
        }
    }
    let Some(raw_sig) = signature_header else {
        return Err(IngressVerifyError::Unauthorized(
            "missing X-Hub-Signature-256 header".into(),
        ));
    };
    let Some(hex_digest) = raw_sig.trim().strip_prefix("sha256=") else {
        return Err(IngressVerifyError::Unauthorized(
            "malformed X-Hub-Signature-256 header".into(),
        ));
    };
    if hex_digest.len() != 64 {
        return Err(IngressVerifyError::Unauthorized(
            "invalid X-Hub-Signature-256 digest length".into(),
        ));
    }
    let provided_bytes = hex::decode(hex_digest).map_err(|_| {
        IngressVerifyError::Unauthorized("invalid X-Hub-Signature-256 hex digest".into())
    })?;

    if hmac_matches(app_secret.as_bytes(), body, &provided_bytes) {
        return Ok(());
    }
    if let Some(prev) = secrets.get("previous_app_secret").filter(|s| !s.is_empty())
        && hmac_matches(prev.as_bytes(), body, &provided_bytes)
    {
        return Ok(());
    }

    Err(IngressVerifyError::Unauthorized(
        "X-Hub-Signature-256 signature mismatch".into(),
    ))
}

fn hmac_matches(secret: &[u8], body: &[u8], provided: &[u8]) -> bool {
    let Ok(mut mac) = HmacSha256::new_from_slice(secret) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(provided).is_ok()
}

fn sanitize_display_name(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(128)
        .collect()
}

fn translate_message(
    route: IngressRoute<'_>,
    phone_number_id: &str,
    contact_names: &BTreeMap<String, String>,
    msg: WebhookMessage,
) -> Result<Option<Incoming>, IngressVerifyError> {
    let wa_id = msg.from.trim().to_owned();
    if !is_valid_wa_id(&wa_id) {
        return Err(IngressVerifyError::Malformed(
            "WhatsApp message missing valid numeric `from` wa_id".into(),
        ));
    }
    let message_id = msg.id.trim().to_owned();
    if message_id.is_empty() || message_id.chars().any(char::is_control) {
        return Err(IngressVerifyError::Malformed(
            "WhatsApp message missing valid `id`".into(),
        ));
    }
    let epoch_secs: i64 = msg.timestamp.trim().parse().map_err(|_| {
        IngressVerifyError::Malformed("WhatsApp message has invalid `timestamp`".into())
    })?;
    let written_at = Timestamp::from_second(epoch_secs).map_err(|_| {
        IngressVerifyError::Malformed("WhatsApp message `timestamp` out of range".into())
    })?;

    let (text, attachments) = match msg.msg_type.as_str() {
        "text" => {
            let body = msg.text.and_then(|t| t.body).unwrap_or_default();
            (body, Vec::new())
        }
        "audio" => {
            let Some(audio) = msg.audio else {
                return Ok(None);
            };
            let att = build_attachment(
                audio.id,
                audio.mime_type.as_deref(),
                None,
                if audio.voice.unwrap_or(false) {
                    "voice-note"
                } else {
                    "audio"
                },
                "audio/ogg",
            )?;
            (String::new(), vec![att])
        }
        "image" => {
            let Some(media) = msg.image else {
                return Ok(None);
            };
            let caption = media.caption.unwrap_or_default();
            let att = build_attachment(
                media.id,
                media.mime_type.as_deref(),
                None,
                "image",
                "image/jpeg",
            )?;
            (caption, vec![att])
        }
        "document" => {
            let Some(doc) = msg.document else {
                return Ok(None);
            };
            let caption = doc.caption.unwrap_or_default();
            let att = build_attachment(
                doc.id,
                doc.mime_type.as_deref(),
                doc.filename.as_deref(),
                "document",
                "application/octet-stream",
            )?;
            (caption, vec![att])
        }
        "video" => {
            let Some(video) = msg.video else {
                return Ok(None);
            };
            let caption = video.caption.unwrap_or_default();
            let att = build_attachment(
                video.id,
                video.mime_type.as_deref(),
                None,
                "video",
                "video/mp4",
            )?;
            (caption, vec![att])
        }
        "sticker" => {
            let Some(sticker) = msg.sticker else {
                return Ok(None);
            };
            let att = build_attachment(
                sticker.id,
                sticker.mime_type.as_deref(),
                None,
                "sticker",
                "image/webp",
            )?;
            (String::new(), vec![att])
        }
        // Reactions, system notices, orders, unsupported, or unknown types are
        // ignored cleanly without dropping other messages in the batch.
        _ => return Ok(None),
    };

    if text.trim().is_empty() && attachments.is_empty() {
        return Ok(None);
    }

    let destination = serde_json::to_string(&WhatsAppDestination {
        wa_id: wa_id.clone(),
        phone_number_id: phone_number_id.to_owned(),
    })
    .map_err(|_| IngressVerifyError::Malformed("cannot encode WhatsApp destination".into()))?;
    let envelope = ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: route.canonical_registration.to_owned(),
        conversation: wa_id.clone(),
        activity_at: written_at,
        destination,
    };
    let reply_reference = serde_json::to_string(&envelope)
        .map_err(|_| IngressVerifyError::Malformed("cannot encode reply reference".into()))?;
    if reply_reference.len() > MAX_REPLY_REFERENCE_BYTES {
        return Err(IngressVerifyError::Malformed(
            "encoded reply reference exceeds size limit".into(),
        ));
    }

    let sender_display = contact_names
        .get(&wa_id)
        .cloned()
        .unwrap_or_else(|| wa_id.clone());

    Ok(Some(Incoming {
        connector: route.connector.to_owned(),
        conversation: wa_id.clone(),
        message: message_id,
        sender: wa_id,
        sender_display: Some(sender_display),
        written_at,
        text,
        is_direct: true,
        thread: None,
        attachments,
        registration: Some(route.canonical_registration.to_owned()),
        reply_reference: Some(reply_reference),
        edit: None,
        channel: None,
    }))
}

fn build_attachment(
    media_id: String,
    raw_mime: Option<&str>,
    filename: Option<&str>,
    stem: &str,
    default_mime: &str,
) -> Result<Attachment, IngressVerifyError> {
    let media_id = media_id.trim().to_owned();
    if !is_valid_media_id(&media_id) {
        return Err(IngressVerifyError::Malformed(
            "WhatsApp attachment carries invalid media id".into(),
        ));
    }
    let media_type = raw_mime
        .map(|m| m.split(';').next().unwrap_or(m).trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty() && !m.chars().any(char::is_control))
        .unwrap_or_else(|| default_mime.to_owned());
    let name = filename
        .map(sanitize_display_name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("{stem}.{}", extension_for_mime(&media_type)));
    Ok(Attachment {
        id: media_id.clone(),
        name,
        media_type,
        size: None,
        locator: Some(media_id),
    })
}

fn extension_for_mime(mime: &str) -> &'static str {
    match mime {
        "audio/ogg" => "ogg",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/mp4" | "audio/aac" => "m4a",
        "audio/amr" => "amr",
        "audio/wav" | "audio/x-wav" => "wav",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "video/mp4" => "mp4",
        "video/3gpp" => "3gp",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        _ => "bin",
    }
}

#[derive(Deserialize)]
struct WebhookPayload {
    object: String,
    #[serde(default)]
    entry: Vec<WebhookEntry>,
}

#[derive(Deserialize)]
struct WebhookEntry {
    #[serde(default)]
    changes: Vec<WebhookChange>,
}

#[derive(Deserialize)]
struct WebhookChange {
    #[serde(default)]
    field: String,
    value: Option<WebhookValue>,
}

#[derive(Deserialize)]
struct WebhookValue {
    metadata: Option<WebhookMetadata>,
    #[serde(default)]
    contacts: Vec<WebhookContact>,
    #[serde(default)]
    messages: Vec<WebhookMessage>,
}

#[derive(Deserialize)]
struct WebhookMetadata {
    phone_number_id: Option<String>,
}

#[derive(Deserialize)]
struct WebhookContact {
    wa_id: Option<String>,
    profile: Option<WebhookProfile>,
}

#[derive(Deserialize)]
struct WebhookProfile {
    name: Option<String>,
}

#[derive(Deserialize)]
struct WebhookMessage {
    #[serde(default)]
    id: String,
    #[serde(default)]
    from: String,
    #[serde(default)]
    timestamp: String,
    #[serde(rename = "type", default)]
    msg_type: String,
    #[serde(default)]
    group_id: Option<String>,
    text: Option<WebhookText>,
    audio: Option<WebhookAudio>,
    image: Option<WebhookMedia>,
    document: Option<WebhookDocument>,
    video: Option<WebhookMedia>,
    sticker: Option<WebhookSticker>,
}

#[derive(Deserialize)]
struct WebhookText {
    body: Option<String>,
}

#[derive(Deserialize)]
struct WebhookAudio {
    id: String,
    mime_type: Option<String>,
    voice: Option<bool>,
}

#[derive(Deserialize)]
struct WebhookMedia {
    id: String,
    mime_type: Option<String>,
    caption: Option<String>,
}

#[derive(Deserialize)]
struct WebhookDocument {
    id: String,
    mime_type: Option<String>,
    filename: Option<String>,
    caption: Option<String>,
}

#[derive(Deserialize)]
struct WebhookSticker {
    id: String,
    mime_type: Option<String>,
}
