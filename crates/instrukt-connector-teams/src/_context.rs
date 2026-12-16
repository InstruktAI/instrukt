//! Teams discussion capture, authoritative addressed-record validation,
//! Adaptive Card `PostOrigin` marker codec, and core-driven context selection
//! (`T7`).

use std::collections::{HashMap, HashSet};

use instrukt_connector::{
    Attachment, CapturedSource, ConnectorError, ContextDecision, ContextScope, ContextSelector,
    Earlier, EarlierFact, OriginEvidence, OriginMalformed, PostOrigin, RequestContext,
};
use teams_protocol::{
    BotCredentials, ConnectorClient, GraphAttachment, GraphChatMessage, GraphClient,
    GraphMessageAuthor, MAX_CONTINUATION_PAGES, is_guid, matches_bot_id, render_graph_html_body,
};
use url::Url;

use crate::_intake::{TeamsConversationKind, TeamsDestination, parse_verified_destination};
use crate::_outside::{OutsideTransport, connector_error};

/// Prefix of the opaque, non-visible `TextBlock.id` carrying [`PostOrigin`]
/// inside shared-space Adaptive Cards.
pub(crate) const ORIGIN_ID_PREFIX: &str = "instrukt:origin:";

/// Graph page size for creation-descending chat message queries.
const CHAT_PAGE_SIZE: usize = 50;

/// Encode a [`PostOrigin`] into an opaque, non-visible Adaptive Card
/// `TextBlock.id` value (shared between T7 capture and T9 outbound).
pub fn encode_post_origin_id(origin: &PostOrigin) -> String {
    format!(
        "{ORIGIN_ID_PREFIX}v{}:{}:{}",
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
    let mut parts = rest.split(':');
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
    if parts.next().is_some() {
        return Some(OriginEvidence::Malformed(OriginMalformed::InvalidDigest));
    }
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
    }))
}

/// Whether `msg` is independently proven to be authored by our bot application.
pub(crate) fn is_own_bot_message(msg: &GraphChatMessage, bot_app_id: &str) -> bool {
    match &msg.from {
        GraphMessageAuthor::Application {
            id, identity_type, ..
        } => {
            matches_bot_id(id, bot_app_id)
                && identity_type
                    .as_deref()
                    .is_none_or(|kind| kind.eq_ignore_ascii_case("bot"))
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

fn bot_mention_at_ids(msg: &GraphChatMessage, bot_app_id: &str) -> Vec<String> {
    msg.mentions
        .iter()
        .filter(|m| {
            m.application_id
                .as_deref()
                .is_some_and(|app| matches_bot_id(app, bot_app_id))
                && m.application_identity_type
                    .as_deref()
                    .is_none_or(|t| t.eq_ignore_ascii_case("bot"))
        })
        .map(|m| m.id.to_string())
        .collect()
}

fn has_bot_mention(msg: &GraphChatMessage, bot_app_id: &str) -> bool {
    !bot_mention_at_ids(msg, bot_app_id).is_empty()
}

/// Inputs for capturing a Teams discussion.
pub(crate) struct CaptureInputs<'a> {
    pub registration: &'a str,
    pub tenant_id: &'a str,
    pub bot_app_id: &'a str,
    pub creds: &'a BotCredentials,
    pub context_messages: usize,
    pub graph: &'a GraphClient,
    pub connector: &'a ConnectorClient,
    pub transport: &'a OutsideTransport,
}

/// Capture the addressed Teams message and its strictly earlier discussion
/// context, driving `selector` newest-first and returning authoritative
/// attachment references from the addressed Graph record for shared scopes.
pub(crate) async fn capture_discussion(
    inputs: &CaptureInputs<'_>,
    conversation: &str,
    message_id: &str,
    fallback_text: &str,
    context: RequestContext<'_>,
    selector: &mut dyn ContextSelector,
) -> Result<CapturedSource, ConnectorError> {
    let (_envelope, dest, service_url) = parse_verified_destination(
        inputs.registration,
        inputs.tenant_id,
        inputs.bot_app_id,
        conversation,
        context,
    )?;

    selector.set_limit(inputs.context_messages);

    match dest.kind {
        TeamsConversationKind::Personal => Ok(CapturedSource {
            display: None,
            fallback_label: Some("Teams personal chat".to_owned()),
            text: fallback_text.to_owned(),
            selected_newest_first: Vec::new(),
            attachments: None,
        }),
        TeamsConversationKind::GroupChat => {
            capture_group_chat(inputs, &dest, message_id, fallback_text, selector).await
        }
        TeamsConversationKind::Channel => {
            capture_channel_thread(
                inputs,
                &dest,
                &service_url,
                message_id,
                fallback_text,
                selector,
            )
            .await
        }
    }
}

async fn capture_group_chat(
    inputs: &CaptureInputs<'_>,
    dest: &TeamsDestination,
    message_id: &str,
    fallback_text: &str,
    selector: &mut dyn ContextSelector,
) -> Result<CapturedSource, ConnectorError> {
    let mut next_link: Option<String> = None;
    let mut seen_links = HashSet::new();
    let mut pages = 0usize;

    let mut addressed_record: Option<GraphChatMessage> = None;
    let mut selected_newest_first = Vec::new();
    let mut speaker_emails: HashMap<String, Option<String>> = HashMap::new();
    let mut stopped = false;

    loop {
        if pages >= MAX_CONTINUATION_PAGES {
            if addressed_record.is_none() {
                return Err(ConnectorError::new(
                    "group chat pagination exceeded budget before locating addressed message",
                ));
            }
            break;
        }
        pages += 1;

        let page = inputs
            .graph
            .list_chat_messages_page(
                inputs.creds,
                &dest.conversation_id,
                CHAT_PAGE_SIZE,
                next_link.as_deref(),
            )
            .await
            .map_err(|err| connector_error(err, inputs.transport))?;

        for msg in page.items {
            // Verify message belongs to this tenant & chat container.
            if let Some(tid) = msg.tenant_id.as_deref()
                && !tid.eq_ignore_ascii_case(&dest.tenant_id)
            {
                continue;
            }
            if let Some(cid) = msg.chat_id.as_deref()
                && cid != dest.conversation_id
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

            if stopped {
                break;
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

        if stopped {
            break;
        }

        match page.next_link {
            None => break,
            Some(link) => {
                if !seen_links.insert(link.clone()) {
                    return Err(ConnectorError::new(
                        "group chat continuation cycle detected",
                    ));
                }
                next_link = Some(link);
            }
        }
    }

    let addressed = addressed_record.ok_or_else(|| {
        ConnectorError::new(format!(
            "addressed message `{message_id}` not found in Teams group chat"
        ))
    })?;

    let text = render_addressed_text(&addressed, inputs.bot_app_id, fallback_text);
    let attachments = extract_graph_attachments(&addressed, None);

    Ok(CapturedSource {
        display: None,
        fallback_label: Some("Teams group chat".to_owned()),
        text,
        selected_newest_first,
        attachments: Some(attachments),
    })
}

async fn capture_channel_thread(
    inputs: &CaptureInputs<'_>,
    dest: &TeamsDestination,
    service_url: &Url,
    message_id: &str,
    fallback_text: &str,
    selector: &mut dyn ContextSelector,
) -> Result<CapturedSource, ConnectorError> {
    let channel_id = dest
        .channel_id
        .as_deref()
        .ok_or_else(|| ConnectorError::new("channel destination missing channel_id"))?;
    let root_id = dest
        .thread_root_id
        .as_deref()
        .ok_or_else(|| ConnectorError::new("channel destination missing thread_root_id"))?;
    let team_guid = resolve_team_aad_group_id(inputs, dest, service_url).await?;

    // 1. Fetch the thread root message.
    let root_msg = inputs
        .graph
        .get_channel_message(inputs.creds, &team_guid, channel_id, root_id)
        .await
        .map_err(|err| connector_error(err, inputs.transport))?;

    validate_channel_container(&root_msg, &dest.tenant_id, &team_guid, channel_id)?;
    if root_msg.id != root_id {
        return Err(ConnectorError::new(
            "fetched channel thread root ID does not match expected thread root",
        ));
    }

    // 2. Fetch ALL thread replies before choosing newest-first (Graph reply
    //    ordering is unspecified); fail on budget exhaustion or cycles.
    let mut replies = Vec::new();
    let mut next_link: Option<String> = None;
    let mut seen_links = HashSet::new();
    let mut pages = 0usize;

    loop {
        if pages >= MAX_CONTINUATION_PAGES {
            return Err(ConnectorError::new(
                "channel reply pagination exceeded maximum page budget",
            ));
        }
        pages += 1;

        let page = inputs
            .graph
            .list_channel_replies_page(
                inputs.creds,
                &team_guid,
                channel_id,
                root_id,
                CHAT_PAGE_SIZE,
                next_link.as_deref(),
            )
            .await
            .map_err(|err| connector_error(err, inputs.transport))?;

        for reply in page.items {
            // Exclude records from unrelated threads, channels, or tenants.
            if validate_channel_container(&reply, &dest.tenant_id, &team_guid, channel_id).is_err()
            {
                continue;
            }
            if reply.reply_to_id.as_deref() != Some(root_id) {
                continue;
            }
            replies.push(reply);
        }

        match page.next_link {
            None => break,
            Some(link) => {
                if !seen_links.insert(link.clone()) {
                    return Err(ConnectorError::new(
                        "channel reply continuation cycle detected",
                    ));
                }
                next_link = Some(link);
            }
        }
    }

    // 3. Locate and validate the exact addressed record (root or reply).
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

    // 4. Assemble strictly earlier eligible thread records and sort newest-first.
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

    // 5. Offer newest-first to selector, enriching ONLY on Take.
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

    let text = render_addressed_text(&addressed, inputs.bot_app_id, fallback_text);
    let attachments =
        extract_graph_attachments(&addressed, Some((&team_guid, channel_id, root_id)));

    Ok(CapturedSource {
        display: None,
        fallback_label: Some("Teams channel thread".to_owned()),
        text,
        selected_newest_first,
        attachments: Some(attachments),
    })
}

async fn resolve_team_aad_group_id(
    inputs: &CaptureInputs<'_>,
    dest: &TeamsDestination,
    service_url: &Url,
) -> Result<String, ConnectorError> {
    if let Some(aad_id) = dest.team_aad_group_id.as_deref()
        && is_guid(aad_id)
    {
        return Ok(aad_id.to_owned());
    }
    let team_id = dest
        .team_id
        .as_deref()
        .ok_or_else(|| ConnectorError::new("channel destination missing team_id"))?;
    let details = inputs
        .connector
        .get_team_details(inputs.creds, service_url, team_id)
        .await
        .map_err(|err| connector_error(err, inputs.transport))?;
    if !is_guid(&details.aad_group_id) {
        return Err(ConnectorError::new(
            "Teams team details returned an invalid aadGroupId",
        ));
    }
    Ok(details.aad_group_id)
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
    if msg.deleted || !msg.message_type.eq_ignore_ascii_case("message") {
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
    if !has_bot_mention(msg, bot_app_id) {
        return Err(ConnectorError::new(
            "addressed Graph record does not carry a matching bot mention entity",
        ));
    }
    Ok(())
}

fn is_eligible_earlier(msg: &GraphChatMessage) -> bool {
    !msg.deleted
        && msg.message_type.eq_ignore_ascii_case("message")
        && !matches!(msg.from, GraphMessageAuthor::Unknown)
}

fn is_strictly_earlier(candidate: &GraphChatMessage, addressed: &GraphChatMessage) -> bool {
    if candidate.id == addressed.id {
        return false;
    }
    match (candidate.created_at, addressed.created_at) {
        (Some(c), Some(a)) => c < a || (c == a && candidate.id < addressed.id),
        // If timestamps are absent, rely on distinct IDs in provider order.
        _ => true,
    }
}

async fn offer_earlier(
    inputs: &CaptureInputs<'_>,
    msg: &GraphChatMessage,
    selector: &mut dyn ContextSelector,
    speaker_emails: &mut HashMap<String, Option<String>>,
    out: &mut Vec<Earlier>,
) -> Result<ContextDecision, ConnectorError> {
    let own = is_own_bot_message(msg, inputs.bot_app_id);
    let origin = decode_origin_from_message(msg, inputs.bot_app_id);
    let addressed = !own && has_bot_mention(msg, inputs.bot_app_id);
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
        Ok(None) => None,
        // Speaker email enrichment is best-effort on missing/forbidden users,
        // while transient outages propagate so capture retries cleanly.
        Err(err) if err.is_transient() => {
            return Err(connector_error(err, inputs.transport));
        }
        Err(_) => None,
    };
    cache.insert(key, email.clone());
    Ok(email)
}

fn render_addressed_text(msg: &GraphChatMessage, bot_app_id: &str, fallback_text: &str) -> String {
    let strip_ids = bot_mention_at_ids(msg, bot_app_id);
    let rendered = if msg.body_content_type.eq_ignore_ascii_case("html") {
        render_graph_html_body(&msg.body_content, &strip_ids)
    } else {
        msg.body_content.trim().to_owned()
    };
    if rendered.is_empty() && !fallback_text.trim().is_empty() {
        fallback_text.to_owned()
    } else {
        rendered
    }
}

fn render_message_text(msg: &GraphChatMessage, own: bool) -> String {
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
/// while excluding pasted URLs, cards, and non-file attachments.
fn extract_graph_attachments(
    msg: &GraphChatMessage,
    channel_ctx: Option<(&str, &str, &str)>,
) -> Vec<Attachment> {
    let mut out = Vec::new();
    for att in &msg.attachments {
        if let GraphAttachment::Reference {
            id,
            name,
            content_url,
        } = att
        {
            let locator = content_url.as_deref().and_then(credential_free_https_url);
            out.push(Attachment {
                id: id.clone(),
                name: name.clone(),
                media_type: media_type_from_filename(name),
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
            let reply_part = if msg.id == root_id {
                ""
            } else {
                msg.id.as_str()
            };
            out.push(Attachment {
                id: hc.id.clone(),
                name: format!("hosted-{}", hc.id),
                media_type,
                size: None,
                locator: Some(format!(
                    "teams-hosted:{team_guid}|{channel_id}|{root_id}|{reply_part}|{}",
                    hc.id
                )),
            });
        }
    }
    out
}

fn credential_free_https_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("https://{host}:{port}{}", parsed.path()),
        None => format!("https://{host}{}", parsed.path()),
    })
}

fn media_type_from_filename(name: &str) -> String {
    match name
        .rsplit_once('.')
        .map(|(_, ext)| ext.trim().to_ascii_lowercase())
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
