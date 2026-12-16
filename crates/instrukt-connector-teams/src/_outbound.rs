//! Verified outbound Microsoft Teams posting (`T9`, `@architecture#Outbound reference and origin`):
//! - Personal replies use native extended Markdown text carrying opaque
//!   [`PostOrigin`] metadata in `channelData` (never visible in message text).
//! - Shared-space replies (group chats and channel threads) wrap verbatim text
//!   in an Adaptive Card `TextBlock` carrying `encode_post_origin_id(origin)` in
//!   its non-visible `id`, round-tripping with T7 discussion capture.
//! - Channel replies target strictly the verified thread root via
//!   `reply_to_channel_thread` and NEVER fall back to a top-level channel post.
//! - Single attempt per piece: post-send uncertainty surfaces as `AnswerError`
//!   without internal retries.
//! - Private direct messages require a verified personal `TeamsDestination`
//!   matching the exact recipient and active registration.
//! - Status updates emit best-effort typing indicators only (never persistent
//!   progress posts).

use instrukt_connector::{
    AnswerError, AnswerReceipt, ConnectorError, DirectMessageError, DirectMessageReceipt,
    MAX_REPLY_REFERENCE_BYTES, Place, PostOrigin, ReplyReferenceEnvelope, RequestContext,
};
use serde_json::json;
use teams_protocol::{
    BotCredentials, Clock, ConnectorClient, OutboundPayload, ProtocolError, validate_service_url,
};
use url::Url;

use crate::_context::encode_post_origin_id;
use crate::_intake::{TeamsConversationKind, TeamsDestination, parse_verified_destination};
use crate::_outside::{OutsideTransport, connector_error};

/// Non-origin `TextBlock.id` used on shared-space system refusals so T7
/// discussion capture never mistakes a refusal for a session-authored origin.
const REFUSAL_TEXT_BLOCK_ID: &str = "instrukt:refusal";

/// Non-origin `TextBlock.id` used on shared-space availability notices and
/// terminal error replies so T7 never mistakes them for a session origin.
const NOTICE_TEXT_BLOCK_ID: &str = "instrukt:notice";

/// Inputs for outbound Teams connector calls.
pub(crate) struct OutboundInputs<'a> {
    pub registration: &'a str,
    pub tenant_id: &'a str,
    pub bot_app_id: &'a str,
    pub creds: &'a BotCredentials,
    pub connector: &'a ConnectorClient,
    pub transport: &'a OutsideTransport,
    pub clock: &'a Clock,
}

/// Post one answer piece through the verified audience destination.
pub(crate) async fn post_answer(
    inputs: &OutboundInputs<'_>,
    conversation: &str,
    part: &str,
    origin: Option<&PostOrigin>,
    context: RequestContext<'_>,
) -> Result<AnswerReceipt, AnswerError> {
    let (_env, dest, service_url) = parse_verified_destination(
        inputs.registration,
        inputs.tenant_id,
        inputs.bot_app_id,
        conversation,
        context,
    )
    .map_err(|err| AnswerError { cause: err.cause })?;

    let payload = match dest.kind {
        TeamsConversationKind::Personal => OutboundPayload::PersonalText {
            text: part.to_owned(),
            channel_data: origin.map(|o| json!({ "instruktOrigin": encode_post_origin_id(o) })),
        },
        TeamsConversationKind::GroupChat | TeamsConversationKind::Channel => {
            OutboundPayload::SharedCard {
                text: part.to_owned(),
                text_block_id: origin
                    .map(encode_post_origin_id)
                    .unwrap_or_else(|| NOTICE_TEXT_BLOCK_ID.to_owned()),
            }
        }
    };

    let receipt = send_to_destination(inputs, &dest, &service_url, &payload)
        .await
        .map_err(|err| AnswerError {
            cause: connector_error(err, inputs.transport).cause,
        })?;

    Ok(AnswerReceipt {
        message_id: (!receipt.id.is_empty()).then_some(receipt.id),
        posted_at: Some((inputs.clock)()),
    })
}

/// Post a fixed refusal message through the verified audience destination.
pub(crate) async fn post_turn_away(
    inputs: &OutboundInputs<'_>,
    conversation: &str,
    text: &str,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    let (_env, dest, service_url) = parse_verified_destination(
        inputs.registration,
        inputs.tenant_id,
        inputs.bot_app_id,
        conversation,
        context,
    )?;

    let payload = match dest.kind {
        TeamsConversationKind::Personal => OutboundPayload::PersonalText {
            text: text.to_owned(),
            channel_data: None,
        },
        TeamsConversationKind::GroupChat | TeamsConversationKind::Channel => {
            OutboundPayload::SharedCard {
                text: text.to_owned(),
                text_block_id: REFUSAL_TEXT_BLOCK_ID.to_owned(),
            }
        }
    };

    send_to_destination(inputs, &dest, &service_url, &payload)
        .await
        .map(|_| ())
        .map_err(|err| connector_error(err, inputs.transport))
}

/// Post a bounded unavailable notice through the verified audience destination.
pub(crate) async fn post_unavailable_notice(
    inputs: &OutboundInputs<'_>,
    conversation: &str,
    text: &str,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    let (_env, dest, service_url) = parse_verified_destination(
        inputs.registration,
        inputs.tenant_id,
        inputs.bot_app_id,
        conversation,
        context,
    )?;

    let payload = match dest.kind {
        TeamsConversationKind::Personal => OutboundPayload::PersonalText {
            text: text.to_owned(),
            channel_data: None,
        },
        TeamsConversationKind::GroupChat | TeamsConversationKind::Channel => {
            OutboundPayload::SharedCard {
                text: text.to_owned(),
                text_block_id: NOTICE_TEXT_BLOCK_ID.to_owned(),
            }
        }
    };

    send_to_destination(inputs, &dest, &service_url, &payload)
        .await
        .map(|_| ())
        .map_err(|err| connector_error(err, inputs.transport))
}

/// Send a private direct message (such as a personal MCP sign-in link or
/// outcome notice) strictly to a verified personal destination belonging to
/// `recipient` under the active registration. Refuses shared destinations,
/// mismatched recipients, or missing/stale references before any provider call.
pub(crate) async fn post_direct_message(
    inputs: &OutboundInputs<'_>,
    recipient: &str,
    text: &str,
    context: RequestContext<'_>,
) -> Result<DirectMessageReceipt, DirectMessageError> {
    let reg = context.registration.ok_or_else(|| {
        DirectMessageError::Final(
            "Teams direct message requires a verified registration binding".into(),
        )
    })?;
    if reg != inputs.registration {
        return Err(DirectMessageError::Final(
            "Teams direct message registration does not match active connector registration".into(),
        ));
    }
    let raw_ref = context.reply_reference.ok_or_else(|| {
        DirectMessageError::Final(
            "Teams direct message requires a verified personal destination reference".into(),
        )
    })?;
    if raw_ref.len() > MAX_REPLY_REFERENCE_BYTES {
        return Err(DirectMessageError::Final(
            "Teams reply reference exceeds maximum permitted size".into(),
        ));
    }
    let envelope: ReplyReferenceEnvelope = serde_json::from_str(raw_ref).map_err(|_| {
        DirectMessageError::Final("malformed Teams reply reference envelope".into())
    })?;
    envelope
        .validate(inputs.registration, &envelope.conversation)
        .map_err(|reason| DirectMessageError::Final(reason.into()))?;
    let dest: TeamsDestination = serde_json::from_str(&envelope.destination)
        .map_err(|_| DirectMessageError::Final("malformed Teams destination payload".into()))?;

    if !dest.tenant_id.eq_ignore_ascii_case(inputs.tenant_id) {
        return Err(DirectMessageError::Final(
            "Teams direct message tenant does not match active connector tenant".into(),
        ));
    }
    if !teams_protocol::matches_bot_id(&dest.bot_app_id, inputs.bot_app_id) {
        return Err(DirectMessageError::Final(
            "Teams direct message bot identity does not match active connector app".into(),
        ));
    }
    if dest.kind != TeamsConversationKind::Personal {
        return Err(DirectMessageError::Final(
            "refusing to deliver private direct message to a shared Teams conversation".into(),
        ));
    }
    if !dest.sender_aad_id.eq_ignore_ascii_case(recipient) {
        return Err(DirectMessageError::Final(
            "Teams personal destination does not match the intended recipient".into(),
        ));
    }
    if dest.conversation_id != envelope.conversation {
        return Err(DirectMessageError::Final(
            "Teams personal destination conversation does not match envelope conversation".into(),
        ));
    }
    let service_url = validate_service_url(&dest.service_url)
        .map_err(|err| DirectMessageError::Final(err.to_string()))?;

    let payload = OutboundPayload::PersonalText {
        text: text.to_owned(),
        channel_data: None,
    };
    let receipt = inputs
        .connector
        .send_chat_message(inputs.creds, &service_url, &dest.conversation_id, &payload)
        .await
        .map_err(|err| {
            let transient = err.is_transient();
            let cause = connector_error(err, inputs.transport).cause;
            if transient {
                DirectMessageError::Retryable(cause)
            } else {
                DirectMessageError::Final(cause)
            }
        })?;

    Ok(DirectMessageReceipt {
        channel: Some(dest.conversation_id),
        message_id: (!receipt.id.is_empty()).then_some(receipt.id),
    })
}

/// Emit a best-effort Teams typing indicator when `text.is_some()`. Clearing
/// (`None`) is a no-op so Teams never posts persistent progress messages.
pub(crate) async fn post_status(
    inputs: &OutboundInputs<'_>,
    place: &Place,
    text: Option<&str>,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    let (_env, dest, service_url) = parse_verified_destination(
        inputs.registration,
        inputs.tenant_id,
        inputs.bot_app_id,
        &place.0,
        context,
    )?;
    if text.is_none() {
        return Ok(());
    }
    inputs
        .connector
        .send_typing(inputs.creds, &service_url, &dest.conversation_id)
        .await
        .map_err(|err| connector_error(err, inputs.transport))
}

async fn send_to_destination(
    inputs: &OutboundInputs<'_>,
    dest: &TeamsDestination,
    service_url: &Url,
    payload: &OutboundPayload,
) -> Result<teams_protocol::ActivityReceipt, ProtocolError> {
    match dest.kind {
        TeamsConversationKind::Personal | TeamsConversationKind::GroupChat => {
            inputs
                .connector
                .send_chat_message(inputs.creds, service_url, &dest.conversation_id, payload)
                .await
        }
        TeamsConversationKind::Channel => {
            let channel_id = dest
                .channel_id
                .as_deref()
                .ok_or(ProtocolError::InvalidInput(
                    "channel destination missing channel_id",
                ))?;
            let root_id = dest
                .thread_root_id
                .as_deref()
                .ok_or(ProtocolError::InvalidInput(
                    "channel destination missing thread_root_id",
                ))?;
            // Strictly reply inside the verified channel thread; NEVER retry as
            // a top-level channel post.
            inputs
                .connector
                .reply_to_channel_thread(inputs.creds, service_url, channel_id, root_id, payload)
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::_declaration::TEAMS_MESSAGE_LIMIT;

    #[test]
    fn declared_character_limit_fits_adaptive_card_with_worst_case_json_escaping() {
        // Worst-case JSON escaping expands every character to 6 bytes (`\u0001`).
        let worst_text = "\u{0001}".repeat(TEAMS_MESSAGE_LIMIT);
        let origin = PostOrigin {
            version: 1,
            nonce: "0123456789abcdef0123456789abcdef".to_owned(),
            digest: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        };
        let card_body = json!({
            "type": "message",
            "attachments": [{
                "contentType": "application/vnd.microsoft.card.adaptive",
                "content": {
                    "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                    "type": "AdaptiveCard",
                    "version": "1.4",
                    "body": [{
                        "type": "TextBlock",
                        "id": encode_post_origin_id(&origin),
                        "text": worst_text,
                        "wrap": true,
                    }],
                },
            }],
        });
        let encoded = serde_json::to_vec(&card_body).expect("serialize");
        // Teams Bot Connector activity body limit is 28 KB (28 * 1024 = 28672 bytes).
        assert!(
            encoded.len() < 24 * 1024,
            "worst-case serialized Adaptive Card ({} bytes) must stay well below 28 KB",
            encoded.len()
        );
    }
}
