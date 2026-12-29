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
//! - Outreach goes to the destination target resolution confirmed. It is an
//!   Adaptive Card in personal chats too, because a marker in `channelData`
//!   cannot be read back there.
//! - Private direct messages go to the exact recipient's personal chat, named
//!   by a verified reference or opened for them, and never to a shared one.
//! - Status updates emit best-effort typing indicators only (never persistent
//!   progress posts).

use instrukt_connector::{
    AnswerError, AnswerReceipt, ConnectorError, DirectMessageError, DirectMessageReceipt, Place,
    PostOrigin, RequestContext, VoiceTranscript,
};
use serde_json::json;
use teams_protocol::{
    ActivityReceipt, BotCredentials, CardMention, Clock, ConnectorClient, GraphClient,
    OutboundPayload, ProtocolError, is_guid, outbound_body_json_len,
};
use url::Url;

use crate::_context::{VOICE_TRANSCRIPT_ELEMENT_ID, encode_post_origin_id};
use crate::_declaration::TEAMS_MESSAGE_LIMIT;
use crate::_intake::{
    TeamsDestination, TeamsTarget, check_registration, parse_verified_destination,
    parse_verified_envelope, verified_envelope,
};
use crate::_outside::{connector_error, with_wait_scope};
use crate::_personal;
use crate::_standing::full_member;
use crate::_targets::{OutreachTarget, TargetInputs, outreach_destination, personal_chat_of};
use crate::LOG_TARGET;

/// Conservative serialized JSON byte ceiling for one Teams voice transcript
/// Adaptive Card activity (well below Bot Connector's 28 KB Adaptive Card limit).
const TEAMS_VOICE_CARD_MAX_BYTES: usize = 24 * 1024;

/// Non-origin `TextBlock.id` used on shared-space system refusals so
/// discussion capture never mistakes a refusal for a session-authored origin.
const REFUSAL_TEXT_BLOCK_ID: &str = "instrukt:refusal";

/// Non-origin `TextBlock.id` used on shared-space availability notices and
/// terminal error replies so capture never mistakes them for a session origin.
const NOTICE_TEXT_BLOCK_ID: &str = "instrukt:notice";

/// Non-origin `TextBlock.id` of outreach sent outside any session, so a
/// personal chat read back tells it from private notices.
pub(crate) const OUTREACH_TEXT_BLOCK_ID: &str = "instrukt:outreach";

/// Inputs for outbound Teams connector calls.
pub(crate) struct OutboundInputs<'a> {
    pub company: &'a str,
    pub connector_name: &'a str,
    pub registration: &'a str,
    pub tenant_id: &'a str,
    pub bot_app_id: &'a str,
    pub creds: &'a BotCredentials,
    pub connector: &'a ConnectorClient,
    pub graph: &'a GraphClient,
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
        let refused = |err: ConnectorError| AnswerError::new(err.cause);
        let envelope =
            verified_envelope(inputs.registration, Some(conversation), context).map_err(refused)?;
        if let Some((target, service_url)) =
            outreach_destination(&envelope, inputs.tenant_id, inputs.bot_app_id).map_err(refused)?
        {
            return post_outreach(inputs, &target, &service_url, part, origin)
                .await
                .map_err(refused);
        }
        let (_env, dest, service_url) = parse_verified_destination(
            inputs.registration,
            inputs.tenant_id,
            inputs.bot_app_id,
            conversation,
            context,
        )
        .map_err(refused)?;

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
            .map_err(|err| AnswerError::new(connector_error(err).cause))?;

        Ok(answer_receipt(inputs, receipt))
    })
    .await
}

fn answer_receipt(inputs: &OutboundInputs<'_>, receipt: ActivityReceipt) -> AnswerReceipt {
    AnswerReceipt {
        message_id: (!receipt.id.is_empty()).then_some(receipt.id),
        posted_at: Some((inputs.clock)()),
    }
}

/// Post one outreach piece to a resolved destination.
async fn post_outreach(
    inputs: &OutboundInputs<'_>,
    target: &OutreachTarget,
    service_url: &Url,
    part: &str,
    origin: Option<&PostOrigin>,
) -> Result<AnswerReceipt, ConnectorError> {
    if origin.is_some_and(|origin| origin.answer_to.is_some()) {
        require_answer_return_readable(inputs, target).await?;
    }
    let payload = OutboundPayload::SharedCard {
        text: part.to_owned(),
        text_block_id: origin
            .map_or_else(|| OUTREACH_TEXT_BLOCK_ID.to_owned(), encode_post_origin_id),
    };
    let sent = match target {
        OutreachTarget::Personal { chat_id, .. } | OutreachTarget::GroupChat { chat_id } => {
            inputs
                .connector
                .send_chat_message(inputs.creds, service_url, chat_id, &payload)
                .await
        }
        // Addressing the channel itself starts a new post at its top.
        OutreachTarget::Channel { channel_id, .. } => {
            inputs
                .connector
                .send_chat_message(inputs.creds, service_url, channel_id, &payload)
                .await
        }
        OutreachTarget::Thread {
            channel_id,
            root_id,
        } => {
            inputs
                .connector
                .reply_to_channel_thread(inputs.creds, service_url, channel_id, root_id, &payload)
                .await
        }
    };
    match sent {
        Ok(receipt) => Ok(answer_receipt(inputs, receipt)),
        Err(ProtocolError::Forbidden { status: 403, .. } | ProtocolError::NotFound { .. }) => {
            Err(ConnectorError::new(
                "Teams did not accept the message there: the app was removed from that conversation, or writing in it is blocked",
            ))
        }
        Err(error) => Err(connector_error(error)),
    }
}

/// Confirm the connector can read discussion history in `target` before
/// posting an outreach question that promises to bring the answer back.
async fn require_answer_return_readable(
    inputs: &OutboundInputs<'_>,
    target: &OutreachTarget,
) -> Result<(), ConnectorError> {
    let wrap = |err: ConnectorError| ConnectorError {
        cause: format!(
            "nothing was posted: the answer could not be brought back: {}",
            err.cause
        ),
        wait: err.wait,
    };
    match target {
        OutreachTarget::Personal { recipient, .. } => {
            _personal::require_readable(inputs.graph, inputs.creds, recipient)
                .await
                .map_err(wrap)
        }
        OutreachTarget::GroupChat { chat_id } => inputs
            .graph
            .list_chat_messages_page(inputs.creds, chat_id, 1, None)
            .await
            .map(|_| ())
            .map_err(|err| {
                if matches!(err, ProtocolError::Forbidden { status: 403, .. }) {
                    wrap(ConnectorError::new(
                        "Teams does not let this app read messages in that group chat; reinstall the app with `ChatMessage.Read.Chat` consent",
                    ))
                } else {
                    wrap(connector_error(err))
                }
            }),
        OutreachTarget::Channel {
            channel_id,
            team_id: Some(team_id),
        } => inputs
            .graph
            .list_channel_messages(inputs.creds, team_id, channel_id, 1)
            .await
            .map(|_| ())
            .map_err(|err| {
                if matches!(err, ProtocolError::Forbidden { status: 403, .. }) {
                    wrap(ConnectorError::new(
                        "Teams does not let this app read messages in that channel; reinstall the app with `ChannelMessage.Read.Group` consent",
                    ))
                } else {
                    wrap(connector_error(err))
                }
            }),
        OutreachTarget::Channel { team_id: None, .. } => Err(wrap(ConnectorError::new(
            "the team of that channel is unknown, so its discussion history cannot be verified",
        ))),
        // Target resolution already read the thread root via `get_channel_message`,
        // proving `ChannelMessage.Read.Group` consent on this channel.
        OutreachTarget::Thread { .. } => Ok(()),
    }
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

/// Why an unavailable notice posted without mentioning the waiting member.
#[derive(Clone, Copy)]
enum MentionOmitted {
    InvalidMemberId,
    LookupFailed,
    MemberNotFound,
    NotFullMember,
    IdentityMismatch,
    MissingDisplayName,
}

impl MentionOmitted {
    const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidMemberId => "invalid_member_id",
            Self::LookupFailed => "lookup_failed",
            Self::MemberNotFound => "member_not_found",
            Self::NotFullMember => "not_full_member",
            Self::IdentityMismatch => "identity_mismatch",
            Self::MissingDisplayName => "missing_display_name",
        }
    }

    fn record(
        self,
        inputs: &OutboundInputs<'_>,
        conversation: &str,
        message: &str,
        error: Option<&ConnectorError>,
    ) {
        tracing::warn!(
            target: LOG_TARGET,
            event = "notice_mention_omitted",
            company = inputs.company,
            connector = inputs.connector_name,
            conversation,
            message,
            item = "waiting_member_mention",
            cause = self.as_str(),
            error = error.map(tracing::field::display),
        );
    }
}

/// Post a bounded unavailable notice through the verified audience destination,
/// mentioning `member` when their verified Entra identity and display name are
/// known without ever fabricating a mention for another member.
pub(crate) async fn post_unavailable_notice(
    inputs: &OutboundInputs<'_>,
    conversation: &str,
    member: &str,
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
        let (mention, omitted) = match resolve_notice_mention(inputs, &dest, member).await {
            Ok(mention) => (Some(mention), None),
            Err(omitted) => (None, Some(omitted)),
        };

        let payload = match &dest.target {
            TeamsTarget::Personal { .. } => match mention {
                Some(mention) => OutboundPayload::NoticeCard {
                    text: text.to_owned(),
                    text_block_id: NOTICE_TEXT_BLOCK_ID.to_owned(),
                    mention: Some(mention),
                },
                None => OutboundPayload::PersonalText {
                    text: text.to_owned(),
                    channel_data: None,
                },
            },
            TeamsTarget::GroupChat { .. } | TeamsTarget::Channel { .. } => {
                OutboundPayload::NoticeCard {
                    text: text.to_owned(),
                    text_block_id: NOTICE_TEXT_BLOCK_ID.to_owned(),
                    mention,
                }
            }
        };

        send_to_destination(inputs, &dest, &service_url, &payload)
            .await
            .map_err(connector_error)?;
        if let Some((cause, error)) = omitted {
            cause.record(
                inputs,
                conversation,
                &dest.reply_to_activity_id,
                error.as_ref(),
            );
        }
        Ok(())
    })
    .await
}

/// Resolve an Adaptive Card user mention strictly for `member`. Uses the
/// activity-recorded display name when `member` matches `dest.sender_aad_id`
/// (requiring zero Graph calls during an outage); otherwise performs one
/// best-effort Entra directory lookup and omits the mention if unavailable or
/// not a full member.
async fn resolve_notice_mention(
    inputs: &OutboundInputs<'_>,
    dest: &TeamsDestination,
    member: &str,
) -> Result<CardMention, (MentionOmitted, Option<ConnectorError>)> {
    if !is_guid(member) {
        return Err((MentionOmitted::InvalidMemberId, None));
    }
    if dest.sender_aad_id.eq_ignore_ascii_case(member)
        && let Some(name) = dest.sender_name.as_deref().and_then(sanitize_mention_name)
    {
        return Ok(CardMention {
            id: member.to_owned(),
            name,
        });
    }
    let user = match inputs.graph.get_directory_user(inputs.creds, member).await {
        Ok(Some(user)) => user,
        Ok(None) => return Err((MentionOmitted::MemberNotFound, None)),
        Err(err) => return Err((MentionOmitted::LookupFailed, Some(connector_error(err)))),
    };
    let Some(admitted) = full_member(user) else {
        return Err((MentionOmitted::NotFullMember, None));
    };
    if !admitted.id.eq_ignore_ascii_case(member) {
        return Err((MentionOmitted::IdentityMismatch, None));
    }
    let Some(name) = sanitize_mention_name(&admitted.name)
        .or_else(|| admitted.email.as_deref().and_then(sanitize_mention_name))
    else {
        return Err((MentionOmitted::MissingDisplayName, None));
    };
    Ok(CardMention {
        id: admitted.id,
        name,
    })
}

fn sanitize_mention_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|ch| *ch != '<' && *ch != '>' && !ch.is_control())
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Send a private direct message (such as a personal MCP sign-in link or
/// outcome notice) strictly to the personal chat with `recipient` under the
/// active registration: the one a verified reference names, or without a
/// reference the one Teams opens for that full member. Refuses shared
/// destinations and mismatched recipients before any provider call.
pub(crate) async fn post_direct_message(
    inputs: &OutboundInputs<'_>,
    targets: &TargetInputs<'_>,
    recipient: &str,
    text: &str,
    context: RequestContext<'_>,
) -> Result<DirectMessageReceipt, DirectMessageError> {
    with_wait_scope(async move {
        let (chat_id, service_url) = if context.reply_reference.is_some() {
            referenced_personal_chat(inputs, recipient, context)?
        } else {
            check_registration(inputs.registration, context)
                .map_err(|err| DirectMessageError::Final(err.cause))?;
            personal_chat_of(targets, recipient)
                .await
                .map_err(|err| DirectMessageError::Final(err.to_string()))?
        };

        let payload = OutboundPayload::PersonalText {
            text: text.to_owned(),
            channel_data: None,
        };
        let receipt = inputs
            .connector
            .send_chat_message(inputs.creds, &service_url, &chat_id, &payload)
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
            channel: Some(chat_id),
            message_id: (!receipt.id.is_empty()).then_some(receipt.id),
        })
    })
    .await
}

/// The personal chat a verified reference names, when it is `recipient`'s.
fn referenced_personal_chat(
    inputs: &OutboundInputs<'_>,
    recipient: &str,
    context: RequestContext<'_>,
) -> Result<(String, Url), DirectMessageError> {
    let refused = |err: ConnectorError| DirectMessageError::Final(err.cause);
    let envelope = verified_envelope(inputs.registration, None, context).map_err(refused)?;
    let outreach =
        outreach_destination(&envelope, inputs.tenant_id, inputs.bot_app_id).map_err(refused)?;
    let (chat_id, owner, service_url) = match outreach {
        Some((OutreachTarget::Personal { chat_id, recipient }, service_url)) => {
            (Some(chat_id), recipient, service_url)
        }
        Some((_, service_url)) => (None, String::new(), service_url),
        None => {
            let (_envelope, dest, service_url) = parse_verified_envelope(
                inputs.registration,
                inputs.tenant_id,
                inputs.bot_app_id,
                None,
                context,
            )
            .map_err(refused)?;
            let chat_id = match dest.target {
                TeamsTarget::Personal { chat_id } => Some(chat_id),
                TeamsTarget::GroupChat { .. } | TeamsTarget::Channel { .. } => None,
            };
            (chat_id, dest.sender_aad_id, service_url)
        }
    };
    let Some(chat_id) = chat_id else {
        return Err(DirectMessageError::Final(
            "refusing to deliver private direct message to a shared Teams conversation".into(),
        ));
    };
    if !owner.eq_ignore_ascii_case(recipient) {
        return Err(DirectMessageError::Final(
            "Teams personal destination does not match the intended recipient".into(),
        ));
    }
    Ok((chat_id, service_url))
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

/// Post verbatim voice transcript(s) through the verified audience destination
/// as Adaptive Card(s) using `RichTextBlock` `TextRun` elements (which never
/// parse Markdown), split across ordered cards within both `TEAMS_MESSAGE_LIMIT`
/// and Bot Connector's serialized payload ceiling.
pub(crate) async fn post_voice_transcript(
    inputs: &OutboundInputs<'_>,
    conversation: &str,
    transcript: VoiceTranscript<'_>,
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
        let pieces = pack_teams_transcript_pieces(
            transcript.speaker,
            transcript.transcripts,
            TEAMS_MESSAGE_LIMIT,
            TEAMS_VOICE_CARD_MAX_BYTES,
        );
        for clips in pieces {
            let payload = OutboundPayload::VoiceTranscriptCard {
                marker_id: VOICE_TRANSCRIPT_ELEMENT_ID.to_owned(),
                speaker: transcript.speaker.map(str::to_owned),
                transcripts: clips,
            };
            send_to_destination(inputs, &dest, &service_url, &payload)
                .await
                .map_err(connector_error)?;
        }
        Ok(())
    })
    .await
}

fn teams_piece_fits(
    speaker: Option<&str>,
    clips: &[String],
    char_limit: usize,
    byte_limit: usize,
) -> bool {
    let rendered_chars: usize = speaker.map_or(0, |s| s.chars().count() + " said:".len())
        + clips.iter().map(|c| c.chars().count() + 2).sum::<usize>();
    if rendered_chars > char_limit {
        return false;
    }
    let payload = OutboundPayload::VoiceTranscriptCard {
        marker_id: VOICE_TRANSCRIPT_ELEMENT_ID.to_owned(),
        speaker: speaker.map(str::to_owned),
        transcripts: clips.to_vec(),
    };
    outbound_body_json_len(&payload) <= byte_limit
}

fn split_teams_clip(
    speaker: Option<&str>,
    clip: &str,
    char_limit: usize,
    byte_limit: usize,
) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = clip;
    while !rest.is_empty() {
        if teams_piece_fits(speaker, &[rest.to_owned()], char_limit, byte_limit) {
            parts.push(rest.to_owned());
            break;
        }
        // Binary search over char offsets for the largest prefix that fits
        // both the rendered character limit and serialized JSON byte ceiling.
        let char_ends: Vec<usize> = rest
            .char_indices()
            .map(|(idx, ch)| idx + ch.len_utf8())
            .collect();
        let mut lo = 1usize;
        let mut hi = char_ends.len();
        let mut best = 1usize;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let candidate = rest[..char_ends[mid - 1]].to_owned();
            if teams_piece_fits(speaker, &[candidate], char_limit, byte_limit) {
                best = mid;
                lo = mid + 1;
            } else {
                hi = mid - 1;
            }
        }
        let max_end = char_ends[best - 1];
        let mut split_at = max_end;
        if let Some(pos) = rest[..max_end].rfind('\n') {
            let after_nl = pos + 1;
            let nl_chars = rest[..after_nl].chars().count();
            if nl_chars >= best / 2 {
                split_at = after_nl;
            }
        }
        parts.push(rest[..split_at].to_owned());
        rest = &rest[split_at..];
    }
    parts
}

pub(crate) fn pack_teams_transcript_pieces(
    speaker: Option<&str>,
    transcripts: &[&str],
    char_limit: usize,
    byte_limit: usize,
) -> Vec<Vec<String>> {
    let mut pieces: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();

    for raw in transcripts {
        if raw.is_empty() {
            continue;
        }
        for chunk in split_teams_clip(speaker, raw, char_limit, byte_limit) {
            if !current.is_empty() {
                let mut candidate = current.clone();
                candidate.push(chunk.clone());
                if !teams_piece_fits(speaker, &candidate, char_limit, byte_limit) {
                    pieces.push(std::mem::take(&mut current));
                }
            }
            current.push(chunk);
        }
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

async fn send_to_destination(
    inputs: &OutboundInputs<'_>,
    dest: &TeamsDestination,
    service_url: &Url,
    payload: &OutboundPayload,
) -> Result<ActivityReceipt, ProtocolError> {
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
