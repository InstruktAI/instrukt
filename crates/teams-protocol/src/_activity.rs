//! Bot Framework Teams activity verification, typed conversation shapes,
//! HTML5 mention extraction/stripping, and typed personal/media attachment
//! extraction.

use html5gum::{Token, Tokenizer};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::_auth::VerifiedBotToken;
use crate::_http::{ProtocolError, service_urls_match, validate_id, validate_service_url};

/// Maximum age accepted for an inbound Teams activity timestamp.
pub const DEFAULT_MAX_ACTIVITY_AGE: SignedDuration = SignedDuration::from_mins(15);

/// Maximum future skew accepted for an inbound Teams activity timestamp.
pub const DEFAULT_MAX_ACTIVITY_FUTURE: SignedDuration = SignedDuration::from_mins(5);

/// Typed Teams conversation shape derived from a verified activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationShape {
    Personal {
        chat_id: String,
    },
    GroupChat {
        chat_id: String,
    },
    Channel {
        team_id: String,
        team_aad_group_id: Option<String>,
        channel_id: String,
        root_message_id: String,
    },
}

/// Sender identity facts carried on a verified Teams message activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivitySender {
    pub aad_object_id: String,
    pub bot_user_id: String,
    pub name: Option<String>,
}

/// Typed personal bot file attachment (`application/vnd.microsoft.teams.file.download.info`).
/// Never retains Microsoft's pre-authenticated `downloadUrl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalFileAttachment {
    pub name: String,
    pub unique_id: String,
    pub file_type: Option<String>,
    pub content_url: Option<Url>,
}

/// Typed Bot Connector media attachment (for example voice notes or inline media).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorMediaAttachment {
    pub id: String,
    pub name: String,
    pub content_type: String,
}

/// Credential-free attachment fact extracted from a verified Teams activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityAttachment {
    PersonalFile(PersonalFileAttachment),
    ConnectorMedia(ConnectorMediaAttachment),
}

/// Verified Teams message activity ready for adapter translation: a new
/// message, or the message as an edit left it.
///
/// Sealed so only [`verify_activity`] can construct a verified witness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedMessageActivity {
    id: String,
    tenant_id: String,
    bot_app_id: String,
    service_url: Url,
    timestamp: Timestamp,
    sender: ActivitySender,
    conversation: ConversationShape,
    text: String,
    bot_mentioned: bool,
    edited: bool,
    attachments: Vec<ActivityAttachment>,
    _sealed: (),
}

impl VerifiedMessageActivity {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn tenant_id(&self) -> &str {
        &self.tenant_id
    }

    pub fn bot_app_id(&self) -> &str {
        &self.bot_app_id
    }

    pub fn service_url(&self) -> &Url {
        &self.service_url
    }

    pub fn timestamp(&self) -> Timestamp {
        self.timestamp
    }

    pub fn sender(&self) -> &ActivitySender {
        &self.sender
    }

    pub fn conversation(&self) -> &ConversationShape {
        &self.conversation
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn bot_mentioned(&self) -> bool {
        self.bot_mentioned
    }

    /// Whether this is an edit, made at [`Self::timestamp`], of the message
    /// [`Self::id`].
    pub fn edited(&self) -> bool {
        self.edited
    }

    pub fn attachments(&self) -> &[ActivityAttachment] {
        &self.attachments
    }
}

/// Result of authenticating and classifying an inbound Teams activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifiedActivity {
    /// A new or edited human message verified against the route's tenant and bot.
    Message(Box<VerifiedMessageActivity>),
    /// Authentic Teams non-message, service, or self activity that needs
    /// no downstream work (receiver answers 200 without publishing).
    Ignored(&'static str),
}

#[derive(Deserialize)]
struct RawActivity {
    #[serde(rename = "type")]
    activity_type: Option<String>,
    id: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "channelId")]
    channel_id: Option<String>,
    #[serde(rename = "serviceUrl")]
    service_url: Option<String>,
    from: Option<RawAccount>,
    recipient: Option<RawAccount>,
    conversation: Option<RawConversation>,
    #[serde(rename = "replyToId")]
    reply_to_id: Option<String>,
    text: Option<String>,
    #[serde(rename = "textFormat")]
    text_format: Option<String>,
    #[serde(default)]
    entities: Vec<RawEntity>,
    #[serde(default)]
    attachments: Vec<RawAttachment>,
    #[serde(rename = "channelData")]
    channel_data: Option<RawChannelData>,
}

#[derive(Deserialize)]
struct RawAccount {
    id: Option<String>,
    name: Option<String>,
    #[serde(rename = "aadObjectId")]
    aad_object_id: Option<String>,
}

#[derive(Deserialize)]
struct RawConversation {
    id: Option<String>,
    #[serde(rename = "conversationType")]
    conversation_type: Option<String>,
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
}

#[derive(Deserialize)]
struct RawEntity {
    #[serde(rename = "type")]
    entity_type: Option<String>,
    mentioned: Option<RawAccount>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct RawAttachment {
    #[serde(rename = "contentType")]
    content_type: Option<String>,
    #[serde(rename = "contentUrl")]
    content_url: Option<String>,
    name: Option<String>,
    content: Option<Value>,
}

#[derive(Deserialize)]
struct RawChannelData {
    tenant: Option<RawIdOnly>,
    channel: Option<RawIdOnly>,
    team: Option<RawTeamData>,
    #[serde(rename = "eventType")]
    event_type: Option<String>,
}

#[derive(Deserialize)]
struct RawIdOnly {
    id: Option<String>,
}

#[derive(Deserialize)]
struct RawTeamData {
    id: Option<String>,
    #[serde(rename = "aadGroupId")]
    aad_group_id: Option<String>,
}

/// Validate and parse raw activity JSON bytes against an already-verified Bot
/// Connector JWT, configured tenant ID, bot app ID, and current wall clock.
pub fn verify_activity(
    body: &[u8],
    token: &VerifiedBotToken,
    expected_tenant_id: &str,
    expected_bot_app_id: &str,
    now: Timestamp,
) -> Result<VerifiedActivity, ProtocolError> {
    let expected_tenant = validate_id(expected_tenant_id, "tenant id")?;
    let expected_app = validate_id(expected_bot_app_id, "bot app id")?;
    if token.audience() != expected_app {
        return Err(ProtocolError::AuthFailed(
            "token audience does not match bot app id",
        ));
    }

    let raw: RawActivity = serde_json::from_slice(body)
        .map_err(|_| ProtocolError::InvalidInput("malformed activity JSON"))?;

    if raw.channel_id.as_deref() != Some("msteams") {
        return Err(ProtocolError::InvalidInput("channelId must be msteams"));
    }

    let service_raw = raw
        .service_url
        .as_deref()
        .ok_or(ProtocolError::InvalidInput("missing serviceUrl"))?;
    let service_url = validate_service_url(service_raw)?;
    if !service_urls_match(&service_url, token.service_url()) {
        return Err(ProtocolError::AuthFailed(
            "activity serviceUrl does not match token claim",
        ));
    }

    let recipient = raw
        .recipient
        .as_ref()
        .ok_or(ProtocolError::InvalidInput("missing recipient"))?;
    let recipient_id = recipient
        .id
        .as_deref()
        .ok_or(ProtocolError::InvalidInput("missing recipient.id"))?;
    if !matches_bot_id(recipient_id, expected_app) {
        return Err(ProtocolError::AuthFailed(
            "recipient does not match bot app id",
        ));
    }

    let conversation = raw
        .conversation
        .as_ref()
        .ok_or(ProtocolError::InvalidInput("missing conversation"))?;
    let conv_tenant = conversation
        .tenant_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let data_tenant = raw
        .channel_data
        .as_ref()
        .and_then(|d| d.tenant.as_ref())
        .and_then(|t| t.id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let resolved_tenant = match (conv_tenant, data_tenant) {
        (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => a,
        (Some(_), Some(_)) => {
            return Err(ProtocolError::AuthFailed("inconsistent tenant identifiers"));
        }
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return Err(ProtocolError::AuthFailed("missing tenant identifier")),
    };
    if !resolved_tenant.eq_ignore_ascii_case(expected_tenant) {
        return Err(ProtocolError::AuthFailed("tenant mismatch"));
    }

    let activity_type = raw
        .activity_type
        .as_deref()
        .ok_or(ProtocolError::InvalidInput("missing activity type"))?;
    let event_type = raw
        .channel_data
        .as_ref()
        .and_then(|d| d.event_type.as_deref());
    let edited = match (activity_type, event_type) {
        ("message", None) => false,
        ("messageUpdate", Some("editMessage")) => true,
        ("message", Some(_)) => return Ok(VerifiedActivity::Ignored("service_event")),
        _ => return Ok(VerifiedActivity::Ignored("non_message_activity")),
    };

    let id = raw
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(ProtocolError::InvalidInput("missing activity id"))?
        .to_owned();

    let ts_raw = raw
        .timestamp
        .as_deref()
        .ok_or(ProtocolError::InvalidInput("missing activity timestamp"))?;
    let timestamp: Timestamp = ts_raw
        .parse()
        .map_err(|_| ProtocolError::InvalidInput("invalid activity timestamp"))?;
    let age = now.duration_since(timestamp);
    if age > DEFAULT_MAX_ACTIVITY_AGE || age < -DEFAULT_MAX_ACTIVITY_FUTURE {
        return Err(ProtocolError::AuthFailed(
            "stale or future activity timestamp",
        ));
    }

    let from = raw
        .from
        .as_ref()
        .ok_or(ProtocolError::InvalidInput("missing from account"))?;
    let from_id = from
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(ProtocolError::InvalidInput("missing from.id"))?;
    if matches_bot_id(from_id, expected_app) {
        return Ok(VerifiedActivity::Ignored("self_post"));
    }
    let Some(sender_oid) = from
        .aad_object_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(VerifiedActivity::Ignored("non_user_sender"));
    };
    validate_id(sender_oid, "sender aadObjectId")?;

    let shape = parse_conversation_shape(
        conversation,
        raw.channel_data.as_ref(),
        raw.reply_to_id.as_deref(),
        &id,
    )?;

    let bot_mention_spans: Vec<String> = raw
        .entities
        .iter()
        .filter(|e| e.entity_type.as_deref() == Some("mention"))
        .filter(|e| {
            e.mentioned
                .as_ref()
                .and_then(|m| m.id.as_deref())
                .is_some_and(|mid| matches_bot_id(mid, expected_app))
        })
        .filter_map(|e| e.text.as_deref().map(str::to_owned))
        .collect();
    let bot_mentioned = !bot_mention_spans.is_empty();

    let raw_text = raw.text.as_deref().unwrap_or("");
    let is_html = raw
        .text_format
        .as_deref()
        .is_none_or(|fmt| fmt.eq_ignore_ascii_case("html") || raw_text.contains("<at"));
    let cleaned_text = if is_html {
        strip_bot_mentions_html(raw_text, &bot_mention_spans)
    } else {
        raw_text.trim().to_owned()
    };

    let attachments = extract_activity_attachments(
        &raw.attachments,
        matches!(shape, ConversationShape::Personal { .. }),
        &service_url,
    );

    Ok(VerifiedActivity::Message(Box::new(
        VerifiedMessageActivity {
            id,
            tenant_id: resolved_tenant.to_owned(),
            bot_app_id: expected_app.to_owned(),
            service_url,
            timestamp,
            sender: ActivitySender {
                aad_object_id: sender_oid.to_owned(),
                bot_user_id: from_id.to_owned(),
                name: from.name.clone(),
            },
            conversation: shape,
            text: cleaned_text,
            bot_mentioned,
            edited,
            attachments,
            _sealed: (),
        },
    )))
}

/// Whether `account_id` identifies the configured Teams bot (`28:<app_id>` or `<app_id>`).
pub fn matches_bot_id(account_id: &str, bot_app_id: &str) -> bool {
    let trimmed = account_id.trim();
    trimmed.eq_ignore_ascii_case(bot_app_id)
        || trimmed
            .strip_prefix("28:")
            .is_some_and(|rest| rest.eq_ignore_ascii_case(bot_app_id))
}

fn parse_conversation_shape(
    conv: &RawConversation,
    channel_data: Option<&RawChannelData>,
    reply_to_id: Option<&str>,
    activity_id: &str,
) -> Result<ConversationShape, ProtocolError> {
    let conv_id = conv
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(ProtocolError::InvalidInput("missing conversation.id"))?;
    let conv_type = conv
        .conversation_type
        .as_deref()
        .ok_or(ProtocolError::InvalidInput("missing conversationType"))?;

    match conv_type {
        "personal" => {
            if conv_id.contains(';') {
                return Err(ProtocolError::InvalidInput(
                    "unexpected thread suffix on personal chat",
                ));
            }
            Ok(ConversationShape::Personal {
                chat_id: conv_id.to_owned(),
            })
        }
        "groupChat" => {
            if conv_id.contains(';') {
                return Err(ProtocolError::InvalidInput(
                    "unexpected thread suffix on group chat",
                ));
            }
            Ok(ConversationShape::GroupChat {
                chat_id: conv_id.to_owned(),
            })
        }
        "channel" => {
            let (base_channel, embedded_root) = match conv_id.split_once(";messageid=") {
                Some((chan, root)) => {
                    if chan.is_empty() || root.is_empty() || root.contains(';') {
                        return Err(ProtocolError::InvalidInput(
                            "malformed channel thread conversation.id",
                        ));
                    }
                    (chan, Some(root))
                }
                None => {
                    if conv_id.contains(';') {
                        return Err(ProtocolError::InvalidInput(
                            "unsupported channel conversation suffix",
                        ));
                    }
                    (conv_id, None)
                }
            };
            let data = channel_data.ok_or(ProtocolError::InvalidInput(
                "channel activity missing channelData",
            ))?;
            let data_channel = data
                .channel
                .as_ref()
                .and_then(|c| c.id.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(ProtocolError::InvalidInput(
                    "missing channelData.channel.id",
                ))?;
            if data_channel != base_channel {
                return Err(ProtocolError::InvalidInput(
                    "channelData.channel.id disagrees with conversation.id",
                ));
            }
            let team = data
                .team
                .as_ref()
                .ok_or(ProtocolError::InvalidInput("missing channelData.team"))?;
            let team_id = team
                .id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(ProtocolError::InvalidInput("missing channelData.team.id"))?
                .to_owned();
            let team_aad_group_id = team
                .aad_group_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let reply_root = reply_to_id.map(str::trim).filter(|s| !s.is_empty());
            let root_message_id = match (embedded_root, reply_root) {
                (Some(a), Some(b)) if a != b => {
                    return Err(ProtocolError::InvalidInput(
                        "inconsistent channel thread root between conversation.id and replyToId",
                    ));
                }
                (Some(a), _) => a.to_owned(),
                (None, Some(b)) => b.to_owned(),
                (None, None) => activity_id.to_owned(),
            };
            Ok(ConversationShape::Channel {
                team_id,
                team_aad_group_id,
                channel_id: data_channel.to_owned(),
                root_message_id,
            })
        }
        _ => Err(ProtocolError::InvalidInput("unsupported conversationType")),
    }
}

/// Extract text from Teams HTML/formatted message bodies using the WHATWG HTML5
/// tokenizer (`html5gum`), stripping ONLY `<at>...</at>` mention spans whose
/// text matches one of the verified bot mention entity spans. Never matches
/// plain-text lookalike names outside `<at>` elements.
pub fn strip_bot_mentions_html(html: &str, bot_mention_spans: &[String]) -> String {
    let target_inner: Vec<String> = bot_mention_spans
        .iter()
        .map(|span| extract_at_inner_text(span))
        .filter(|s| !s.is_empty())
        .collect();
    render_html_body(html, &target_inner, None)
}

/// Render a Microsoft Graph HTML message body to plain text using `html5gum`,
/// optionally stripping `<at id="...">...</at>` spans whose `id` attribute is
/// in `strip_at_ids`.
pub fn render_graph_html_body(html: &str, strip_at_ids: &[String]) -> String {
    render_html_body(html, &[], Some(strip_at_ids))
}

fn extract_at_inner_text(span: &str) -> String {
    let mut out = String::new();
    for Ok(token) in Tokenizer::new(span) {
        if let Token::String(bytes) = token {
            out.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    out.trim().to_owned()
}

fn render_html_body(
    html: &str,
    strip_at_texts: &[String],
    strip_at_ids: Option<&[String]>,
) -> String {
    let mut out = String::new();
    let mut in_at = false;
    let mut at_id: Option<String> = None;
    let mut at_buf = String::new();

    for Ok(token) in Tokenizer::new(html) {
        match token {
            Token::StartTag(tag) => {
                let name = String::from_utf8_lossy(&tag.name).to_ascii_lowercase();
                if name == "at" {
                    in_at = true;
                    at_buf.clear();
                    at_id = tag
                        .attributes
                        .get(b"id".as_slice())
                        .map(|v| String::from_utf8_lossy(v).into_owned());
                } else if matches!(name.as_str(), "br" | "p" | "div" | "li")
                    && !out.is_empty()
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
            Token::EndTag(tag) => {
                let name = String::from_utf8_lossy(&tag.name).to_ascii_lowercase();
                if name == "at" && in_at {
                    let trimmed = at_buf.trim();
                    let matches_text = strip_at_texts
                        .iter()
                        .any(|target| target.eq_ignore_ascii_case(trimmed));
                    let matches_id = strip_at_ids.is_some_and(|ids| {
                        at_id
                            .as_deref()
                            .is_some_and(|id| ids.iter().any(|target| target == id))
                    });
                    if !matches_text && !matches_id {
                        out.push_str(&at_buf);
                    }
                    in_at = false;
                    at_id = None;
                    at_buf.clear();
                } else if matches!(name.as_str(), "p" | "div" | "li")
                    && !out.is_empty()
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
            Token::String(bytes) => {
                let chunk = String::from_utf8_lossy(&bytes);
                if in_at {
                    at_buf.push_str(&chunk);
                } else {
                    out.push_str(&chunk);
                }
            }
            Token::Comment(_)
            | Token::Doctype(_)
            | Token::Error(_)
            | Token::ProcessingInstruction(_) => {}
        }
    }
    if in_at {
        // Unclosed `<at>` tag: preserve literal text rather than dropping.
        out.push_str(&at_buf);
    }
    collapse_spaces_preserving_lines(&out)
}

fn collapse_spaces_preserving_lines(input: &str) -> String {
    let lines: Vec<String> = input
        .lines()
        .map(|line| {
            let mut normalized = String::new();
            let mut prev_space = false;
            for ch in line.trim().chars() {
                if ch == ' ' || ch == '\t' || ch == '\u{00a0}' {
                    if !prev_space {
                        normalized.push(' ');
                        prev_space = true;
                    }
                } else {
                    normalized.push(ch);
                    prev_space = false;
                }
            }
            normalized
        })
        .collect();
    lines.join("\n").trim().to_owned()
}

fn extract_activity_attachments(
    raw: &[RawAttachment],
    is_personal: bool,
    service_url: &Url,
) -> Vec<ActivityAttachment> {
    let mut out = Vec::new();
    for att in raw {
        let Some(content_type) = att.content_type.as_deref() else {
            continue;
        };
        if content_type.eq_ignore_ascii_case("application/vnd.microsoft.teams.file.download.info") {
            if !is_personal {
                continue;
            }
            let Some(content) = att.content.as_ref().and_then(Value::as_object) else {
                continue;
            };
            let Some(unique_id) = content
                .get("uniqueId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let name = att
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("attachment")
                .to_owned();
            let file_type = content
                .get("fileType")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            // Discard `content.downloadUrl` immediately. Retain only an ordinary
            // credential-free HTTPS `contentUrl` with no query or fragment.
            let content_url = att
                .content_url
                .as_deref()
                .and_then(|raw_url| Url::parse(raw_url).ok())
                .filter(|parsed| {
                    parsed.scheme() == "https"
                        && parsed.username().is_empty()
                        && parsed.password().is_none()
                        && parsed.query().is_none()
                        && parsed.fragment().is_none()
                });
            out.push(ActivityAttachment::PersonalFile(PersonalFileAttachment {
                name,
                unique_id: unique_id.to_owned(),
                file_type,
                content_url,
            }));
        } else if is_connector_media_type(content_type)
            && let Some(raw_url) = att.content_url.as_deref()
            && let Some(id) = extract_connector_attachment_id(raw_url, service_url)
        {
            let name = att
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("media")
                .to_owned();
            out.push(ActivityAttachment::ConnectorMedia(
                ConnectorMediaAttachment {
                    id,
                    name,
                    content_type: content_type.to_owned(),
                },
            ));
        }
    }
    out
}

fn is_connector_media_type(content_type: &str) -> bool {
    let lower = content_type.trim().to_ascii_lowercase();
    lower.starts_with("audio/") || lower.starts_with("image/") || lower.starts_with("video/")
}

/// Extract a verified Connector attachment ID from `{service_url}/v3/attachments/{id}/views/...`.
/// Rejects URLs pointing to any host other than `service_url`.
fn extract_connector_attachment_id(raw_url: &str, service_url: &Url) -> Option<String> {
    let parsed = Url::parse(raw_url).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !parsed
            .host_str()
            .zip(service_url.host_str())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments()?.collect();
    let pos = segments.iter().position(|s| *s == "attachments")?;
    let id = segments.get(pos + 1).copied()?;
    validate_id(id, "connector attachment id").ok()?;
    Some(id.to_owned())
}
