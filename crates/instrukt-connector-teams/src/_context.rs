//! Teams discussion capture, authoritative addressed-record validation,
//! Adaptive Card `PostOrigin` marker codec, and core-driven context selection.

use std::collections::{HashMap, HashSet};

use instrukt_connector::{
    Attachment, CapturedSource, ConnectorError, ContextDecision, ContextScope, ContextSelector,
    Earlier, EarlierFact, OriginEvidence, OriginMalformed, PostOrigin, RequestContext,
};
use teams_protocol::{
    BotCredentials, ConnectorClient, GraphAppIdentityType, GraphAttachment, GraphChatMessage,
    GraphClient, GraphMessageAuthor, GraphMessageType, ProtocolError, is_guid, matches_bot_id,
    render_graph_html_body,
};
use url::Url;

use crate::_intake::{
    TeamsAttachmentLocator, TeamsDestination, TeamsTarget, credential_free_https_str,
    media_type_from_extension, parse_verified_destination, resolve_team_aad_group_id,
};
use crate::_outside::{
    BoundedPager, PageLoopError, collect_bounded_pages, connector_error, with_wait_scope,
};
use crate::_personal;

/// Prefix of the opaque, non-visible `TextBlock.id` carrying [`PostOrigin`]
/// inside shared-space Adaptive Cards.
pub(crate) const ORIGIN_ID_PREFIX: &str = "instrukt:origin:";

/// Non-visible Adaptive Card element ID (`RichTextBlock` or `Container`)
/// marking platform voice transcript echo cards so shared-space discussion
/// capture excludes own-bot echo posts before context selection.
pub(crate) const VOICE_TRANSCRIPT_ELEMENT_ID: &str = "instrukt:voice-transcript:v1";

/// Graph page size for creation-descending chat message queries.
pub(crate) const CHAT_PAGE_SIZE: usize = 50;

/// Encode a [`PostOrigin`] into an opaque, non-visible Adaptive Card
/// `TextBlock.id` value shared between discussion capture and outbound replies.
pub fn encode_post_origin_id(origin: &PostOrigin) -> String {
    let answer = origin
        .answer_to
        .as_ref()
        .map(|session| format!(":{session}"))
        .unwrap_or_default();
    format!(
        "{ORIGIN_ID_PREFIX}v{}:{}:{}{answer}",
        origin.version, origin.nonce, origin.digest
    )
}

/// Decode a recognized `instrukt:origin:` `TextBlock.id` into
/// [`OriginEvidence`]. Returns `None` when `id` does not carry the prefix.
pub fn decode_post_origin_id(id: &str) -> Option<OriginEvidence> {
    let rest = id.strip_prefix(ORIGIN_ID_PREFIX)?;
    let rest = match rest.strip_prefix('v') {
        Some(r) => r,
        None => return Some(OriginEvidence::Malformed(OriginMalformed::InvalidVersion)),
    };
    // The waiting session comes last and contains colons itself.
    let mut parts = rest.splitn(4, ':');
    let Some(ver_str) = parts.next() else {
        return Some(OriginEvidence::Malformed(OriginMalformed::MissingPayload));
    };
    let Ok(version) = ver_str.parse::<u8>() else {
        return Some(OriginEvidence::Malformed(OriginMalformed::InvalidVersion));
    };
    let Some(nonce) = parts.next() else {
        return Some(OriginEvidence::Malformed(OriginMalformed::MissingPayload));
    };
    let Some(digest) = parts.next() else {
        return Some(OriginEvidence::Malformed(OriginMalformed::MissingPayload));
    };
    let answer_to = parts.next().map(str::to_owned);
    if nonce.is_empty() {
        return Some(OriginEvidence::Malformed(OriginMalformed::InvalidNonce));
    }
    if digest.is_empty() {
        return Some(OriginEvidence::Malformed(OriginMalformed::InvalidDigest));
    }
    Some(OriginEvidence::Present(PostOrigin {
        version,
        nonce: nonce.to_owned(),
        digest: digest.to_owned(),
        answer_to,
    }))
}

/// Whether `msg` is independently proven to be authored by our bot application.
pub(crate) fn is_own_bot_message(msg: &GraphChatMessage, bot_app_id: &str) -> bool {
    match &msg.from {
        GraphMessageAuthor::Application {
            id, identity_type, ..
        } => {
            matches_bot_id(id, bot_app_id)
                && matches!(identity_type, None | Some(GraphAppIdentityType::Bot))
        }
        GraphMessageAuthor::User { .. } | GraphMessageAuthor::Unknown => false,
    }
}

/// Extract [`OriginEvidence`] ONLY on independently verified bot-authored posts
/// carrying a recognized Adaptive Card `TextBlock.id` marker. A human message
/// copying the marker string ALWAYS yields [`OriginEvidence::Absent`].
pub(crate) fn decode_origin_from_message(
    msg: &GraphChatMessage,
    bot_app_id: &str,
) -> OriginEvidence {
    if !is_own_bot_message(msg, bot_app_id) {
        return OriginEvidence::Absent;
    }
    let mut found: Option<OriginEvidence> = None;
    for attachment in &msg.attachments {
        let GraphAttachment::AdaptiveCard { text_block_ids, .. } = attachment else {
            continue;
        };
        for id in text_block_ids {
            if let Some(evidence) = decode_post_origin_id(id) {
                match (&found, &evidence) {
                    (None, _) => found = Some(evidence),
                    (Some(existing), new) if existing == new => {}
                    _ => return OriginEvidence::Malformed(OriginMalformed::InvalidDigest),
                }
            }
        }
    }
    found.unwrap_or(OriginEvidence::Absent)
}

/// Whether `msg` is an independently verified own-bot platform voice
/// transcript echo card carrying [`VOICE_TRANSCRIPT_ELEMENT_ID`]. A copied
/// marker on a human or third-party message never matches.
pub(crate) fn is_voice_transcript_message(msg: &GraphChatMessage, bot_app_id: &str) -> bool {
    if !is_own_bot_message(msg, bot_app_id) {
        return false;
    }
    msg.attachments.iter().any(|attachment| {
        let GraphAttachment::AdaptiveCard { element_ids, .. } = attachment else {
            return false;
        };
        element_ids
            .iter()
            .any(|id| id == VOICE_TRANSCRIPT_ELEMENT_ID)
    })
}

fn bot_mention_at_ids(msg: &GraphChatMessage, bot_app_id: &str) -> Vec<String> {
    msg.mentions
        .iter()
        .filter(|m| {
            m.application_id
                .as_deref()
                .is_some_and(|app| matches_bot_id(app, bot_app_id))
                && matches!(
                    m.application_identity_type,
                    None | Some(GraphAppIdentityType::Bot)
                )
        })
        .map(|m| m.id.to_string())
        .collect()
}

fn has_bot_mention(msg: &GraphChatMessage, bot_app_id: &str) -> bool {
    !bot_mention_at_ids(msg, bot_app_id).is_empty()
}

/// Inputs for reading a Teams discussion.
pub(crate) struct CaptureInputs<'a> {
    pub company: &'a str,
    pub connector_name: &'a str,
    pub registration: &'a str,
    pub tenant_id: &'a str,
    pub bot_app_id: &'a str,
    pub creds: &'a BotCredentials,
    pub context_messages: usize,
    pub graph: &'a GraphClient,
    pub connector: &'a ConnectorClient,
}

/// Capture the addressed Teams message and its strictly earlier discussion
/// context, driving `selector` newest-first and returning authoritative
/// attachment references from the addressed Graph record for shared scopes
/// while preserving verified Connector media attachments from the activity.
pub(crate) async fn capture_discussion(
    inputs: &CaptureInputs<'_>,
    conversation: &str,
    message_id: &str,
    notified_text: &str,
    context: RequestContext<'_>,
    selector: &mut dyn ContextSelector,
) -> Result<CapturedSource, ConnectorError> {
    with_wait_scope(async move {
        let (envelope, dest, service_url) = parse_verified_destination(
            inputs.registration,
            inputs.tenant_id,
            inputs.bot_app_id,
            conversation,
            context,
        )?;

        selector.set_limit(inputs.context_messages);

        match &dest.target {
            TeamsTarget::Personal { .. } => {
                _personal::capture(
                    inputs,
                    conversation,
                    &dest.sender_aad_id,
                    message_id,
                    notified_text,
                    envelope.activity_at,
                    selector,
                )
                .await
            }
            TeamsTarget::GroupChat { chat_id } => {
                capture_group_chat(
                    inputs,
                    &dest,
                    chat_id,
                    message_id,
                    notified_text,
                    context.incoming_attachments,
                    selector,
                )
                .await
            }
            TeamsTarget::Channel {
                team_id,
                team_aad_group_id,
                channel_id,
                thread_root_id,
            } => {
                capture_channel_thread(
                    inputs,
                    &dest,
                    ChannelThreadRef {
                        team_id,
                        team_aad_group_id: team_aad_group_id.as_deref(),
                        channel_id,
                        root_id: thread_root_id,
                        service_url: &service_url,
                        message_id,
                        notified_text,
                        incoming_attachments: context.incoming_attachments,
                    },
                    selector,
                )
                .await
            }
        }
    })
    .await
}

async fn capture_group_chat(
    inputs: &CaptureInputs<'_>,
    dest: &TeamsDestination,
    chat_id: &str,
    message_id: &str,
    notified_text: &str,
    incoming_attachments: &[Attachment],
    selector: &mut dyn ContextSelector,
) -> Result<CapturedSource, ConnectorError> {
    let mut pager = BoundedPager::new();
    let mut addressed_record: Option<GraphChatMessage> = None;
    let mut selected_newest_first = Vec::new();
    let mut speaker_emails: HashMap<String, Option<String>> = HashMap::new();
    let mut stopped = false;

    while !stopped {
        let items = match pager
            .next_page(|next_link| async move {
                let page = inputs
                    .graph
                    .list_chat_messages_page(
                        inputs.creds,
                        chat_id,
                        CHAT_PAGE_SIZE,
                        next_link.as_deref(),
                    )
                    .await
                    .map_err(connector_error)?;
                Ok::<_, ConnectorError>((page.items, page.next_link))
            })
            .await
        {
            Ok(Some(items)) => items,
            Ok(None) => break,
            Err(PageLoopError::BudgetExceeded) if addressed_record.is_some() => break,
            Err(PageLoopError::BudgetExceeded) => {
                return Err(ConnectorError::new(
                    "group chat pagination exceeded budget before locating addressed message",
                ));
            }
            Err(PageLoopError::Cycle) => {
                return Err(ConnectorError::new(
                    "group chat continuation cycle detected",
                ));
            }
            Err(PageLoopError::Inner(err)) => return Err(err),
        };

        for msg in items {
            if let Some(tid) = msg.tenant_id.as_deref()
                && !tid.eq_ignore_ascii_case(&dest.tenant_id)
            {
                continue;
            }
            if let Some(cid) = msg.chat_id.as_deref()
                && cid != chat_id
            {
                continue;
            }

            if addressed_record.is_none() {
                if msg.id == message_id {
                    validate_addressed_record(&msg, dest, inputs.bot_app_id, None)?;
                    addressed_record = Some(msg);
                }
                continue;
            }

            if !is_eligible_earlier(&msg) {
                continue;
            }
            if let Some(addressed) = &addressed_record
                && !is_strictly_earlier(&msg, addressed)
            {
                continue;
            }

            match offer_earlier(
                inputs,
                &msg,
                selector,
                &mut speaker_emails,
                &mut selected_newest_first,
            )
            .await?
            {
                ContextDecision::Take | ContextDecision::Skip => {}
                ContextDecision::Stop => {
                    stopped = true;
                    break;
                }
            }
        }
    }

    let addressed = addressed_record.ok_or_else(|| {
        ConnectorError::new(format!(
            "addressed message `{message_id}` not found in Teams group chat"
        ))
    })?;

    let text = render_addressed_text(&addressed, inputs.bot_app_id, notified_text);
    let attachments = extract_graph_attachments(&addressed, None, incoming_attachments);

    Ok(CapturedSource {
        display: None,
        fallback_label: Some("Teams group chat".to_owned()),
        text,
        selected_newest_first,
        attachments: Some(attachments),
    })
}

struct ChannelThreadRef<'a> {
    team_id: &'a str,
    team_aad_group_id: Option<&'a str>,
    channel_id: &'a str,
    root_id: &'a str,
    service_url: &'a Url,
    message_id: &'a str,
    notified_text: &'a str,
    incoming_attachments: &'a [Attachment],
}

async fn capture_channel_thread(
    inputs: &CaptureInputs<'_>,
    dest: &TeamsDestination,
    channel: ChannelThreadRef<'_>,
    selector: &mut dyn ContextSelector,
) -> Result<CapturedSource, ConnectorError> {
    let ChannelThreadRef {
        team_id,
        team_aad_group_id,
        channel_id,
        root_id,
        service_url,
        message_id,
        notified_text,
        incoming_attachments,
    } = channel;
    let team_guid = resolve_team_aad_group_id(
        inputs.connector,
        inputs.creds,
        service_url,
        team_id,
        team_aad_group_id,
    )
    .await
    .map_err(connector_error)?;

    let root_msg = inputs
        .graph
        .get_channel_message(inputs.creds, &team_guid, channel_id, root_id)
        .await
        .map_err(connector_error)?;

    validate_channel_container(&root_msg, &dest.tenant_id, &team_guid, channel_id)?;
    if root_msg.id != root_id {
        return Err(ConnectorError::new(
            "fetched channel thread root ID does not match expected thread root",
        ));
    }

    // Fetch all thread replies before ordering newest-first because Graph
    // channel reply ordering is unspecified.
    let all_replies = collect_bounded_pages(|next| {
        let team_guid = team_guid.as_str();
        async move {
            let page = inputs
                .graph
                .list_channel_replies_page(
                    inputs.creds,
                    team_guid,
                    channel_id,
                    root_id,
                    CHAT_PAGE_SIZE,
                    next.as_deref(),
                )
                .await?;
            Ok::<_, ProtocolError>((page.items, page.next_link))
        }
    })
    .await
    .map_err(|err| match err {
        PageLoopError::BudgetExceeded => {
            ConnectorError::new("channel reply pagination exceeded maximum page budget")
        }
        PageLoopError::Cycle => ConnectorError::new("channel reply continuation cycle detected"),
        PageLoopError::Inner(proto) => connector_error(proto),
    })?;

    let replies: Vec<GraphChatMessage> = all_replies
        .into_iter()
        .filter(|reply| {
            validate_channel_container(reply, &dest.tenant_id, &team_guid, channel_id).is_ok()
                && reply.reply_to_id.as_deref() == Some(root_id)
        })
        .collect();

    let addressed = if root_msg.id == message_id {
        validate_addressed_record(&root_msg, dest, inputs.bot_app_id, Some(root_id))?;
        root_msg.clone()
    } else {
        let found = replies
            .iter()
            .find(|r| r.id == message_id)
            .cloned()
            .ok_or_else(|| {
                ConnectorError::new(format!(
                    "addressed message `{message_id}` not found in Teams channel thread"
                ))
            })?;
        validate_addressed_record(&found, dest, inputs.bot_app_id, Some(root_id))?;
        found
    };

    let mut earlier_records = Vec::new();
    if addressed.id != root_msg.id
        && is_eligible_earlier(&root_msg)
        && is_strictly_earlier(&root_msg, &addressed)
    {
        earlier_records.push(root_msg);
    }
    for reply in replies {
        if reply.id == addressed.id {
            continue;
        }
        if is_eligible_earlier(&reply) && is_strictly_earlier(&reply, &addressed) {
            earlier_records.push(reply);
        }
    }
    earlier_records.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });

    let mut selected_newest_first = Vec::new();
    let mut speaker_emails: HashMap<String, Option<String>> = HashMap::new();
    for msg in &earlier_records {
        match offer_earlier(
            inputs,
            msg,
            selector,
            &mut speaker_emails,
            &mut selected_newest_first,
        )
        .await?
        {
            ContextDecision::Take | ContextDecision::Skip => {}
            ContextDecision::Stop => break,
        }
    }

    let text = render_addressed_text(&addressed, inputs.bot_app_id, notified_text);
    let attachments = extract_graph_attachments(
        &addressed,
        Some((&team_guid, channel_id, root_id)),
        incoming_attachments,
    );

    Ok(CapturedSource {
        display: None,
        fallback_label: Some("Teams channel thread".to_owned()),
        text,
        selected_newest_first,
        attachments: Some(attachments),
    })
}

fn validate_channel_container(
    msg: &GraphChatMessage,
    expected_tenant_id: &str,
    expected_team_guid: &str,
    expected_channel_id: &str,
) -> Result<(), ConnectorError> {
    if let Some(tid) = msg.tenant_id.as_deref()
        && !tid.eq_ignore_ascii_case(expected_tenant_id)
    {
        return Err(ConnectorError::new(
            "channel message tenant does not match verified destination",
        ));
    }
    if let Some(team) = msg.channel_team_id.as_deref()
        && !team.eq_ignore_ascii_case(expected_team_guid)
    {
        return Err(ConnectorError::new(
            "channel message team does not match verified destination",
        ));
    }
    if let Some(chan) = msg.channel_id.as_deref()
        && chan != expected_channel_id
    {
        return Err(ConnectorError::new(
            "channel message channel does not match verified destination",
        ));
    }
    Ok(())
}

fn validate_addressed_record(
    msg: &GraphChatMessage,
    dest: &TeamsDestination,
    bot_app_id: &str,
    expected_root_id: Option<&str>,
) -> Result<(), ConnectorError> {
    if msg.deleted || msg.message_type != GraphMessageType::Message {
        return Err(ConnectorError::new(
            "addressed Teams record is deleted or not a user message",
        ));
    }
    if let Some(root_id) = expected_root_id
        && msg.id != root_id
        && msg.reply_to_id.as_deref() != Some(root_id)
    {
        return Err(ConnectorError::new(
            "addressed channel message parent does not match thread root",
        ));
    }
    match &msg.from {
        GraphMessageAuthor::User { id, .. } if id.eq_ignore_ascii_case(&dest.sender_aad_id) => {}
        _ => {
            return Err(ConnectorError::new(
                "addressed Graph record author does not match verified sender",
            ));
        }
    }
    // An edit made since the notification can have removed the mention.
    if msg.last_edited_at.is_none() && !has_bot_mention(msg, bot_app_id) {
        return Err(ConnectorError::new(
            "addressed Graph record does not carry a matching bot mention entity",
        ));
    }
    Ok(())
}

fn is_eligible_earlier(msg: &GraphChatMessage) -> bool {
    !msg.deleted
        && msg.message_type == GraphMessageType::Message
        && !matches!(msg.from, GraphMessageAuthor::Unknown)
}

fn is_strictly_earlier(candidate: &GraphChatMessage, addressed: &GraphChatMessage) -> bool {
    if candidate.id == addressed.id {
        return false;
    }
    match (candidate.created_at, addressed.created_at) {
        (Some(c), Some(a)) => c < a || (c == a && candidate.id < addressed.id),
        _ => false,
    }
}

async fn offer_earlier(
    inputs: &CaptureInputs<'_>,
    msg: &GraphChatMessage,
    selector: &mut dyn ContextSelector,
    speaker_emails: &mut HashMap<String, Option<String>>,
    out: &mut Vec<Earlier>,
) -> Result<ContextDecision, ConnectorError> {
    if is_voice_transcript_message(msg, inputs.bot_app_id) {
        return Ok(ContextDecision::Skip);
    }
    let own = is_own_bot_message(msg, inputs.bot_app_id);
    let origin = decode_origin_from_message(msg, inputs.bot_app_id);
    let addressed = !own && msg.last_edited_at.is_none() && has_bot_mention(msg, inputs.bot_app_id);
    let decision = selector.consider(&EarlierFact {
        id: Some(&msg.id),
        own,
        origin: &origin,
        addressed,
        scope: ContextScope::Conversation,
    });
    if decision != ContextDecision::Take {
        return Ok(decision);
    }

    let (speaker, email) = match &msg.from {
        GraphMessageAuthor::User { id, display_name } => {
            let email = enrich_speaker_email(inputs, id, speaker_emails).await?;
            let name = display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| email.clone())
                .unwrap_or_else(|| id.clone());
            (name, email)
        }
        GraphMessageAuthor::Application {
            id, display_name, ..
        } => {
            let name = display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| id.clone());
            (name, None)
        }
        GraphMessageAuthor::Unknown => ("unknown".to_owned(), None),
    };

    let text = render_message_text(msg, own);
    out.push(Earlier {
        id: Some(msg.id.clone()),
        speaker,
        email,
        own,
        at: msg.created_at,
        text,
        answer_to: None,
    });
    Ok(ContextDecision::Take)
}

async fn enrich_speaker_email(
    inputs: &CaptureInputs<'_>,
    user_id: &str,
    cache: &mut HashMap<String, Option<String>>,
) -> Result<Option<String>, ConnectorError> {
    if !is_guid(user_id) {
        return Ok(None);
    }
    let key = user_id.to_ascii_lowercase();
    if let Some(cached) = cache.get(&key) {
        return Ok(cached.clone());
    }
    let email = match inputs.graph.get_directory_user(inputs.creds, user_id).await {
        Ok(Some(user)) => user
            .mail
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned),
        Ok(None) | Err(ProtocolError::NotFound { .. }) => None,
        Err(err) => return Err(connector_error(err)),
    };
    cache.insert(key, email.clone());
    Ok(email)
}

/// The text of the addressed message: what the notification carried once the
/// record was edited, since that record can already show a later edit.
fn render_addressed_text(msg: &GraphChatMessage, bot_app_id: &str, notified_text: &str) -> String {
    if msg.last_edited_at.is_some() {
        return notified_text.to_owned();
    }
    let strip_ids = bot_mention_at_ids(msg, bot_app_id);
    if msg.body_content_type.eq_ignore_ascii_case("html") {
        render_graph_html_body(&msg.body_content, &strip_ids)
    } else {
        msg.body_content.trim().to_owned()
    }
}

pub(crate) fn render_message_text(msg: &GraphChatMessage, own: bool) -> String {
    let body = if msg.body_content_type.eq_ignore_ascii_case("html") {
        render_graph_html_body(&msg.body_content, &[])
    } else {
        msg.body_content.trim().to_owned()
    };
    if !body.is_empty() {
        return body;
    }
    if own {
        let mut card_lines = Vec::new();
        for att in &msg.attachments {
            if let GraphAttachment::AdaptiveCard { text_blocks, .. } = att {
                for tb in text_blocks {
                    let trimmed = tb.trim();
                    if !trimmed.is_empty() {
                        card_lines.push(trimmed);
                    }
                }
            }
        }
        if !card_lines.is_empty() {
            return card_lines.join("\n");
        }
    }
    String::new()
}

/// Extract authoritative ordered top-level file attachments from the addressed
/// Graph record, preserving order and display names (even when inaccessible)
/// while excluding pasted URLs, cards, and non-file attachments, and retaining
/// verified Bot Connector media attachments carried on the inbound activity
/// (which Graph message reads omit).
fn extract_graph_attachments(
    msg: &GraphChatMessage,
    channel_ctx: Option<(&str, &str, &str)>,
    incoming_attachments: &[Attachment],
) -> Vec<Attachment> {
    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();
    for att in &msg.attachments {
        if let GraphAttachment::Reference {
            id,
            name,
            content_url,
        } = att
        {
            let locator = content_url
                .as_deref()
                .and_then(credential_free_https_str)
                .map(|url| TeamsAttachmentLocator::DriveUrl(url).encode());
            seen_ids.insert(id.clone());
            out.push(Attachment {
                id: id.clone(),
                name: name.clone(),
                media_type: media_type_from_extension(None, name),
                size: None,
                locator,
            });
        }
    }
    if let Some((team_guid, channel_id, root_id)) = channel_ctx {
        for hc in &msg.hosted_contents {
            let media_type = hc
                .content_type
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("application/octet-stream")
                .to_owned();
            let reply_id = (msg.id != root_id).then(|| msg.id.clone());
            seen_ids.insert(hc.id.clone());
            out.push(Attachment {
                id: hc.id.clone(),
                name: format!("hosted-{}", hc.id),
                media_type,
                size: None,
                locator: Some(
                    TeamsAttachmentLocator::ChannelHosted {
                        team_guid: team_guid.to_owned(),
                        channel_id: channel_id.to_owned(),
                        root_id: root_id.to_owned(),
                        reply_id,
                        hosted_id: hc.id.clone(),
                    }
                    .encode(),
                ),
            });
        }
    }
    for att in incoming_attachments {
        if let Some(locator) = att.locator.as_deref()
            && let Some(TeamsAttachmentLocator::ConnectorMedia { media_id }) =
                TeamsAttachmentLocator::parse(locator)
            && media_id == att.id
            && seen_ids.insert(att.id.clone())
        {
            out.push(att.clone());
        }
    }
    out
}
