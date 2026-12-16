//! Verified outbound Microsoft Teams posting:
//! - Personal replies use native extended Markdown text carrying opaque
//!   [`PostOrigin`] metadata in `channelData` (never visible in message text).
//! - Shared-space replies (group chats and channel threads) wrap verbatim text
//!   in an Adaptive Card `TextBlock` carrying `encode_post_origin_id(origin)` in
//!   its non-visible `id`, round-tripping with discussion capture.
//! - Channel replies target strictly the verified thread root via
//!   `reply_to_channel_thread` and NEVER fall back to a top-level channel post.
//! - Single attempt per piece: post-send uncertainty surfaces as `AnswerError`
//!   without internal retries.
//! - Private direct messages require a verified personal `TeamsDestination`
//!   matching the exact recipient and active registration.
//! - Status updates emit best-effort typing indicators only (never persistent
//!   progress posts).

use instrukt_connector::{
    AnswerError, AnswerReceipt, ConnectorError, DirectMessageError, DirectMessageReceipt, Place,
    PostOrigin, RequestContext,
};
use serde_json::json;
use teams_protocol::{BotCredentials, Clock, ConnectorClient, OutboundPayload, ProtocolError};
use url::Url;

use crate::_context::encode_post_origin_id;
use crate::_intake::{
    TeamsDestination, TeamsTarget, parse_verified_destination, parse_verified_envelope,
};
use crate::_outside::{connector_error, with_wait_scope};

/// Non-origin `TextBlock.id` used on shared-space system refusals so
/// discussion capture never mistakes a refusal for a session-authored origin.
const REFUSAL_TEXT_BLOCK_ID: &str = "instrukt:refusal";

/// Non-origin `TextBlock.id` used on shared-space availability notices and
/// terminal error replies so capture never mistakes them for a session origin.
const NOTICE_TEXT_BLOCK_ID: &str = "instrukt:notice";

/// Inputs for outbound Teams connector calls.
pub(crate) struct OutboundInputs<'a> {
    pub registration: &'a str,
    pub tenant_id: &'a str,
    pub bot_app_id: &'a str,
    pub creds: &'a BotCredentials,
    pub connector: &'a ConnectorClient,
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
    with_wait_scope(async move {
        let (_env, dest, service_url) = parse_verified_destination(
            inputs.registration,
            inputs.tenant_id,
            inputs.bot_app_id,
            conversation,
            context,
        )
        .map_err(|err| AnswerError { cause: err.cause })?;

        let payload = match &dest.target {
            TeamsTarget::Personal { .. } => OutboundPayload::PersonalText {
                text: part.to_owned(),
                channel_data: origin.map(|o| json!({ "instruktOrigin": encode_post_origin_id(o) })),
            },
            TeamsTarget::GroupChat { .. } | TeamsTarget::Channel { .. } => {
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
                cause: connector_error(err).cause,
            })?;

        Ok(AnswerReceipt {
            message_id: (!receipt.id.is_empty()).then_some(receipt.id),
            posted_at: Some((inputs.clock)()),
        })
    })
    .await
}

/// Post a fixed refusal message through the verified audience destination.
pub(crate) async fn post_turn_away(
    inputs: &OutboundInputs<'_>,
    conversation: &str,
    text: &str,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    with_wait_scope(async move {
        let (_env, dest, service_url) = parse_verified_destination(
            inputs.registration,
            inputs.tenant_id,
            inputs.bot_app_id,
            conversation,
            context,
        )?;

        let payload = match &dest.target {
            TeamsTarget::Personal { .. } => OutboundPayload::PersonalText {
                text: text.to_owned(),
                channel_data: None,
            },
            TeamsTarget::GroupChat { .. } | TeamsTarget::Channel { .. } => {
                OutboundPayload::SharedCard {
                    text: text.to_owned(),
                    text_block_id: REFUSAL_TEXT_BLOCK_ID.to_owned(),
                }
            }
        };

        send_to_destination(inputs, &dest, &service_url, &payload)
            .await
            .map(|_| ())
            .map_err(connector_error)
    })
    .await
}

/// Post a bounded unavailable notice through the verified audience destination.
pub(crate) async fn post_unavailable_notice(
    inputs: &OutboundInputs<'_>,
    conversation: &str,
    text: &str,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    with_wait_scope(async move {
        let (_env, dest, service_url) = parse_verified_destination(
            inputs.registration,
            inputs.tenant_id,
            inputs.bot_app_id,
            conversation,
            context,
        )?;

        let payload = match &dest.target {
            TeamsTarget::Personal { .. } => OutboundPayload::PersonalText {
                text: text.to_owned(),
                channel_data: None,
            },
            TeamsTarget::GroupChat { .. } | TeamsTarget::Channel { .. } => {
                OutboundPayload::SharedCard {
                    text: text.to_owned(),
                    text_block_id: NOTICE_TEXT_BLOCK_ID.to_owned(),
                }
            }
        };

        send_to_destination(inputs, &dest, &service_url, &payload)
            .await
            .map(|_| ())
            .map_err(connector_error)
    })
    .await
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
    with_wait_scope(async move {
        let (_envelope, dest, service_url) = parse_verified_envelope(
            inputs.registration,
            inputs.tenant_id,
            inputs.bot_app_id,
            None,
            context,
        )
        .map_err(|err| DirectMessageError::Final(err.cause))?;

        let TeamsTarget::Personal { chat_id } = &dest.target else {
            return Err(DirectMessageError::Final(
                "refusing to deliver private direct message to a shared Teams conversation".into(),
            ));
        };
        if !dest.sender_aad_id.eq_ignore_ascii_case(recipient) {
            return Err(DirectMessageError::Final(
                "Teams personal destination does not match the intended recipient".into(),
            ));
        }

        let payload = OutboundPayload::PersonalText {
            text: text.to_owned(),
            channel_data: None,
        };
        let receipt = inputs
            .connector
            .send_chat_message(inputs.creds, &service_url, chat_id, &payload)
            .await
            .map_err(|err| {
                let transient = err.is_transient();
                let cause = connector_error(err).cause;
                if transient {
                    DirectMessageError::Retryable(cause)
                } else {
                    DirectMessageError::Final(cause)
                }
            })?;

        Ok(DirectMessageReceipt {
            channel: Some(chat_id.clone()),
            message_id: (!receipt.id.is_empty()).then_some(receipt.id),
        })
    })
    .await
}

/// Emit a best-effort Teams typing indicator when `text.is_some()`. Clearing
/// (`None`) is a no-op so Teams never posts persistent progress messages.
pub(crate) async fn post_status(
    inputs: &OutboundInputs<'_>,
    place: &Place,
    text: Option<&str>,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    with_wait_scope(async move {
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
        let conv_id = dest.target.conversation_id();
        inputs
            .connector
            .send_typing(inputs.creds, &service_url, &conv_id)
            .await
            .map_err(connector_error)
    })
    .await
}

async fn send_to_destination(
    inputs: &OutboundInputs<'_>,
    dest: &TeamsDestination,
    service_url: &Url,
    payload: &OutboundPayload,
) -> Result<teams_protocol::ActivityReceipt, ProtocolError> {
    match &dest.target {
        TeamsTarget::Personal { chat_id } | TeamsTarget::GroupChat { chat_id } => {
            inputs
                .connector
                .send_chat_message(inputs.creds, service_url, chat_id, payload)
                .await
        }
        TeamsTarget::Channel {
            channel_id,
            thread_root_id,
            ..
        } => {
            // Strictly reply inside the verified channel thread; NEVER retry as
            // a top-level channel post.
            inputs
                .connector
                .reply_to_channel_thread(
                    inputs.creds,
                    service_url,
                    channel_id,
                    thread_root_id,
                    payload,
                )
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
        let card_body = teams_protocol::build_outbound_body(&OutboundPayload::SharedCard {
            text: worst_text,
            text_block_id: encode_post_origin_id(&origin),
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
