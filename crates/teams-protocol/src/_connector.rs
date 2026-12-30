//! Microsoft Teams Bot Connector REST client: chat sends, channel thread
//! replies, typing indicator, team details, and Connector media downloads.

use std::sync::Arc;

use http::HeaderMap;
use http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::_auth::{AccessToken, BotCredentials, TokenAudience, TokenProvider};
use crate::_http::{
    HttpMethod, HttpRequest, HttpResponse, HttpTransport, MAX_JSON_RESPONSE_BYTES, ProtocolError,
    RequestKind, encode_segment, map_http_status, map_transport_error, validate_id,
    validate_service_url,
};

/// Microsoft's public-cloud service URL for a message that answers no incoming
/// activity, which would otherwise have brought its own.
pub const PROACTIVE_SERVICE_URL: &str = "https://smba.trafficmanager.net/teams";

/// Verified Microsoft Entra user mention for an Adaptive Card notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardMention {
    /// Verified Microsoft Entra object ID (`aadObjectId`).
    pub id: String,
    /// Display name rendered inside `<at>...</at>` and `mentioned.name`.
    pub name: String,
}

/// Outbound Bot Connector message payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboundPayload {
    /// Native extended Markdown text for personal chats, carrying optional
    /// opaque activity metadata (`channelData`).
    PersonalText {
        text: String,
        channel_data: Option<Value>,
    },
    /// Adaptive Card with a single wrapped `TextBlock` whose non-visible `id`
    /// carries the caller's opaque authorship marker for shared spaces.
    SharedCard { text: String, text_block_id: String },
    /// Adaptive Card notice carrying an optional verified Entra-ID user mention
    /// (`msteams.entities`) for unavailability notices.
    NoticeCard {
        text: String,
        text_block_id: String,
        mention: Option<CardMention>,
    },
    /// Adaptive Card rendering a platform voice transcript echo using
    /// `RichTextBlock` `TextRun` elements (which never parse Markdown) so
    /// unaltered speaker names render bold before normal-weight `" said:"` and
    /// verbatim transcripts render inside emphasized quote containers, tagged
    /// with non-visible `marker_id` for context exclusion.
    VoiceTranscriptCard {
        marker_id: String,
        speaker: Option<String>,
        transcripts: Vec<String>,
    },
}

/// Serialized JSON byte size of the Bot Connector activity body for `payload`.
pub fn outbound_body_json_len(payload: &OutboundPayload) -> usize {
    serde_json::to_vec(&build_outbound_body(payload))
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

/// Receipt returned by Bot Connector after posting a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityReceipt {
    pub id: String,
}

/// Teams team details returned by `GET /v3/teams/{teamId}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamDetails {
    pub id: String,
    pub name: Option<String>,
    pub aad_group_id: String,
}

/// Bounded media bytes returned from Connector media or Graph downloads.
#[derive(Clone, PartialEq, Eq)]
pub struct DownloadedMedia {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
}

impl std::fmt::Debug for DownloadedMedia {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadedMedia")
            .field("bytes_len", &self.bytes.len())
            .field("content_type", &self.content_type)
            .finish()
    }
}

#[derive(Deserialize)]
struct SendReceiptRaw {
    id: Option<String>,
}

#[derive(Deserialize)]
struct TeamDetailsRaw {
    id: Option<String>,
    name: Option<String>,
    #[serde(rename = "aadGroupId")]
    aad_group_id: Option<String>,
}

/// Narrow Bot Connector REST client over an injected single-attempt transport.
pub struct ConnectorClient {
    transport: Arc<dyn HttpTransport>,
    tokens: Arc<TokenProvider>,
}

impl ConnectorClient {
    pub fn new(transport: Arc<dyn HttpTransport>, tokens: Arc<TokenProvider>) -> Self {
        Self { transport, tokens }
    }

    /// Post a message to a personal chat or group chat conversation.
    /// Single attempt: uncertain post-send failures return
    /// [`ProtocolError::UncertainWrite`] and are never retried internally.
    pub async fn send_chat_message(
        &self,
        creds: &BotCredentials,
        service_url: &Url,
        conversation_id: &str,
        payload: &OutboundPayload,
    ) -> Result<ActivityReceipt, ProtocolError> {
        let base = validate_service_url(service_url.as_str())?;
        let conv_seg = encode_segment(conversation_id)?;
        let url = join_connector_path(&base, &format!("/v3/conversations/{conv_seg}/activities"))?;
        let token = self
            .tokens
            .bot_token(creds, TokenAudience::BotFramework)
            .await?;
        self.post_activity(&token, url, build_outbound_body(payload))
            .await
    }

    /// Open the personal chat between the bot and the tenant user
    /// `user_aad_id`, returning its conversation id: the existing one when there
    /// is one. Nothing is posted. Forbidden when the app is not installed for
    /// that person.
    pub async fn open_personal_chat(
        &self,
        creds: &BotCredentials,
        service_url: &Url,
        user_aad_id: &str,
    ) -> Result<String, ProtocolError> {
        let kind = RequestKind::ConnectorOpenPersonalChat;
        let base = validate_service_url(service_url.as_str())?;
        let member = validate_id(user_aad_id, "user id")?;
        let url = join_connector_path(&base, "/v3/conversations")?;
        let token = self
            .tokens
            .bot_token(creds, TokenAudience::BotFramework)
            .await?;
        let resp = self
            .post_json(
                kind,
                &token,
                url,
                &json!({
                    "bot": { "id": format!("28:{}", creds.app_id) },
                    "isGroup": false,
                    "members": [{ "id": member }],
                    "tenantId": creds.tenant_id,
                    "channelData": { "tenant": { "id": creds.tenant_id } },
                }),
            )
            .await?;
        serde_json::from_slice::<SendReceiptRaw>(&resp.body)
            .ok()
            .and_then(|raw| raw.id)
            .filter(|id| !id.trim().is_empty())
            .ok_or(ProtocolError::Decode {
                operation: kind.as_str(),
            })
    }

    /// Post a reply strictly inside a Teams channel thread
    /// (`{channel_id};messageid={root_message_id}`). Never falls back to a
    /// top-level channel post.
    pub async fn reply_to_channel_thread(
        &self,
        creds: &BotCredentials,
        service_url: &Url,
        channel_id: &str,
        root_message_id: &str,
        payload: &OutboundPayload,
    ) -> Result<ActivityReceipt, ProtocolError> {
        let base = validate_service_url(service_url.as_str())?;
        if channel_id.trim().is_empty() || root_message_id.trim().is_empty() {
            return Err(ProtocolError::InvalidInput(
                "channel_id and root_message_id must be nonempty",
            ));
        }
        let thread_conv = format!("{channel_id};messageid={root_message_id}");
        let conv_seg = encode_segment(&thread_conv)?;
        let root_seg = encode_segment(root_message_id)?;
        let url = join_connector_path(
            &base,
            &format!("/v3/conversations/{conv_seg}/activities/{root_seg}"),
        )?;
        let token = self
            .tokens
            .bot_token(creds, TokenAudience::BotFramework)
            .await?;
        self.post_activity(&token, url, build_outbound_body(payload))
            .await
    }

    /// Send a transient typing indicator activity (best-effort; no persistent post).
    pub async fn send_typing(
        &self,
        creds: &BotCredentials,
        service_url: &Url,
        conversation_id: &str,
    ) -> Result<(), ProtocolError> {
        let base = validate_service_url(service_url.as_str())?;
        let conv_seg = encode_segment(conversation_id)?;
        let url = join_connector_path(&base, &format!("/v3/conversations/{conv_seg}/activities"))?;
        let token = self
            .tokens
            .bot_token(creds, TokenAudience::BotFramework)
            .await?;
        self.post_json(
            RequestKind::ConnectorTyping,
            &token,
            url,
            &json!({ "type": "typing" }),
        )
        .await
        .map(|_| ())
    }

    /// Place the bot's own reaction `reaction_id` on message `message_id` of
    /// `conversation_id`, which for a channel message names its thread. Teams
    /// answers a repeated reaction like a new one. A failure on its side, like no
    /// answer at all, leaves open whether the reaction was placed.
    pub async fn add_reaction(
        &self,
        creds: &BotCredentials,
        service_url: &Url,
        conversation_id: &str,
        message_id: &str,
        reaction_id: &str,
    ) -> Result<(), ProtocolError> {
        let kind = RequestKind::ConnectorReaction;
        let base = validate_service_url(service_url.as_str())?;
        let conversation = encode_segment(conversation_id)?;
        let message = encode_segment(message_id)?;
        let reaction = encode_segment(reaction_id)?;
        let url = join_connector_path(
            &base,
            &format!("/v3/conversations/{conversation}/activities/{message}/reactions/{reaction}"),
        )?;
        let token = self
            .tokens
            .bot_token(creds, TokenAudience::BotFramework)
            .await?;
        // A PUT without a length is refused by some servers, and the HTTP
        // client states none for a request without a body.
        let mut headers = bearer_headers(&token)?;
        headers.insert(CONTENT_LENGTH, http::HeaderValue::from_static("0"));
        let resp = self
            .transport
            .send(HttpRequest {
                kind,
                method: HttpMethod::Put,
                url,
                headers,
                body: None,
                max_response_bytes: MAX_JSON_RESPONSE_BYTES,
            })
            .await
            .map_err(|e| map_transport_error(kind, e))?;
        match resp.status {
            200..=299 => Ok(()),
            408 | 500..=599 => Err(ProtocolError::UncertainWrite {
                operation: kind.as_str(),
            }),
            status => Err(map_http_status(kind, status)),
        }
    }

    /// Resolve a Teams `team_id` (`19:...@thread.tacv2`) to its Entra group GUID
    /// (`aadGroupId`) via `GET /v3/teams/{teamId}`.
    pub async fn get_team_details(
        &self,
        creds: &BotCredentials,
        service_url: &Url,
        team_id: &str,
    ) -> Result<TeamDetails, ProtocolError> {
        let base = validate_service_url(service_url.as_str())?;
        let team_seg = encode_segment(team_id)?;
        let url = join_connector_path(&base, &format!("/v3/teams/{team_seg}"))?;
        let token = self
            .tokens
            .bot_token(creds, TokenAudience::BotFramework)
            .await?;
        let resp = self
            .transport
            .send(HttpRequest {
                kind: RequestKind::ConnectorTeamDetails,
                method: HttpMethod::Get,
                url,
                headers: bearer_headers(&token)?,
                body: None,
                max_response_bytes: MAX_JSON_RESPONSE_BYTES,
            })
            .await
            .map_err(|e| map_transport_error(RequestKind::ConnectorTeamDetails, e))?;
        if resp.status != 200 {
            return Err(map_http_status(
                RequestKind::ConnectorTeamDetails,
                resp.status,
            ));
        }
        let raw: TeamDetailsRaw =
            serde_json::from_slice(&resp.body).map_err(|_| ProtocolError::Decode {
                operation: RequestKind::ConnectorTeamDetails.as_str(),
            })?;
        let aad_group_id = raw
            .aad_group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(ProtocolError::Decode {
                operation: RequestKind::ConnectorTeamDetails.as_str(),
            })?;
        validate_id(aad_group_id, "team aadGroupId")?;
        Ok(TeamDetails {
            id: raw.id.unwrap_or_else(|| team_id.to_owned()),
            name: raw.name,
            aad_group_id: aad_group_id.to_owned(),
        })
    }

    /// Download a bounded Bot Connector media attachment by its verified
    /// attachment ID (`GET /v3/attachments/{attachment_id}/views/{view_id}`).
    pub async fn download_attachment_view(
        &self,
        creds: &BotCredentials,
        service_url: &Url,
        attachment_id: &str,
        view_id: &str,
        max_bytes: usize,
    ) -> Result<DownloadedMedia, ProtocolError> {
        let base = validate_service_url(service_url.as_str())?;
        let att_seg = encode_segment(validate_id(attachment_id, "attachment id")?)?;
        let view_seg = encode_segment(validate_id(view_id, "attachment view id")?)?;
        let url = join_connector_path(
            &base,
            &format!("/v3/attachments/{att_seg}/views/{view_seg}"),
        )?;
        let token = self
            .tokens
            .bot_token(creds, TokenAudience::BotFramework)
            .await?;
        let resp = self
            .transport
            .send(HttpRequest {
                kind: RequestKind::ConnectorAttachment,
                method: HttpMethod::Get,
                url,
                headers: bearer_headers(&token)?,
                body: None,
                max_response_bytes: max_bytes,
            })
            .await
            .map_err(|e| map_transport_error(RequestKind::ConnectorAttachment, e))?;
        if resp.status != 200 {
            return Err(map_http_status(
                RequestKind::ConnectorAttachment,
                resp.status,
            ));
        }
        if resp.body.len() > max_bytes {
            return Err(ProtocolError::TooLarge { max_bytes });
        }
        let content_type = resp
            .headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        Ok(DownloadedMedia {
            bytes: resp.body,
            content_type,
        })
    }

    async fn post_json(
        &self,
        kind: RequestKind,
        token: &AccessToken,
        url: Url,
        body: &Value,
    ) -> Result<HttpResponse, ProtocolError> {
        let bytes = serde_json::to_vec(body)
            .map_err(|_| ProtocolError::InvalidInput("Bot Connector body serialization failed"))?;
        let mut headers = bearer_headers(token)?;
        headers.insert(
            CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        let resp = self
            .transport
            .send(HttpRequest {
                kind,
                method: HttpMethod::Post,
                url,
                headers,
                body: Some(bytes),
                max_response_bytes: MAX_JSON_RESPONSE_BYTES,
            })
            .await
            .map_err(|e| map_transport_error(kind, e))?;
        if !(200..300).contains(&resp.status) {
            return Err(map_http_status(kind, resp.status));
        }
        Ok(resp)
    }

    async fn post_activity(
        &self,
        token: &AccessToken,
        url: Url,
        body: Value,
    ) -> Result<ActivityReceipt, ProtocolError> {
        let resp = self
            .post_json(RequestKind::ConnectorSend, token, url, &body)
            .await?;
        // HTTP 2xx confirms Teams accepted the post; returning a decode error
        // here would prompt callers to retry and double-post to users, so an
        // empty or undecodable receipt body yields an empty receipt ID.
        let raw: SendReceiptRaw =
            serde_json::from_slice(&resp.body).unwrap_or(SendReceiptRaw { id: None });
        Ok(ActivityReceipt {
            id: raw.id.unwrap_or_default(),
        })
    }
}

/// Build the JSON Bot Connector activity body for an [`OutboundPayload`].
fn build_outbound_body(payload: &OutboundPayload) -> Value {
    match payload {
        OutboundPayload::PersonalText { text, channel_data } => {
            let mut body = json!({
                "type": "message",
                "textFormat": "markdown",
                "text": text,
            });
            if let Some(cd) = channel_data
                && let Some(obj) = body.as_object_mut()
            {
                obj.insert("channelData".to_owned(), cd.clone());
            }
            body
        }
        OutboundPayload::SharedCard {
            text,
            text_block_id,
        } => json!({
            "type": "message",
            "attachments": [{
                "contentType": "application/vnd.microsoft.card.adaptive",
                "content": {
                    "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                    "type": "AdaptiveCard",
                    "version": "1.4",
                    "body": [{
                        "type": "TextBlock",
                        "id": text_block_id,
                        "text": text,
                        "wrap": true,
                    }],
                },
            }],
        }),
        OutboundPayload::NoticeCard {
            text,
            text_block_id,
            mention,
        } => {
            let (body_text, msteams) = match mention {
                Some(CardMention { id, name }) => {
                    let at_tag = format!("<at>{name}</at>");
                    (
                        format!("{at_tag} {text}"),
                        Some(json!({
                            "entities": [{
                                "type": "mention",
                                "text": at_tag,
                                "mentioned": {
                                    "id": id,
                                    "name": name,
                                },
                            }],
                        })),
                    )
                }
                None => (text.clone(), None),
            };
            let mut content = json!({
                "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                "type": "AdaptiveCard",
                "version": "1.4",
                "body": [{
                    "type": "TextBlock",
                    "id": text_block_id,
                    "text": body_text,
                    "wrap": true,
                }],
            });
            if let Some(msteams) = msteams
                && let Some(obj) = content.as_object_mut()
            {
                obj.insert("msteams".to_owned(), msteams);
            }
            json!({
                "type": "message",
                "attachments": [{
                    "contentType": "application/vnd.microsoft.card.adaptive",
                    "content": content,
                }],
            })
        }
        OutboundPayload::VoiceTranscriptCard {
            marker_id,
            speaker,
            transcripts,
        } => {
            let mut body_items =
                Vec::with_capacity(transcripts.len() + usize::from(speaker.is_some()));
            if let Some(name) = speaker {
                body_items.push(json!({
                    "type": "RichTextBlock",
                    "id": marker_id,
                    "inlines": [
                        {
                            "type": "TextRun",
                            "text": name,
                            "weight": "bolder",
                        },
                        {
                            "type": "TextRun",
                            "text": " said:",
                            "weight": "default",
                        },
                    ],
                }));
            }
            for (idx, clip) in transcripts.iter().enumerate() {
                let mut container = json!({
                    "type": "Container",
                    "style": "emphasis",
                    "items": [{
                        "type": "RichTextBlock",
                        "inlines": [
                            { "type": "TextRun", "text": "\u{201C}" },
                            { "type": "TextRun", "text": clip },
                            { "type": "TextRun", "text": "\u{201D}" },
                        ],
                    }],
                });
                if speaker.is_none()
                    && idx == 0
                    && let Some(obj) = container.as_object_mut()
                {
                    obj.insert("id".to_owned(), json!(marker_id));
                }
                body_items.push(container);
            }
            json!({
                "type": "message",
                "attachments": [{
                    "contentType": "application/vnd.microsoft.card.adaptive",
                    "content": {
                        "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                        "type": "AdaptiveCard",
                        "version": "1.4",
                        "body": body_items,
                    },
                }],
            })
        }
    }
}

fn join_connector_path(base: &Url, suffix: &str) -> Result<Url, ProtocolError> {
    let base_str = base.as_str().trim_end_matches('/');
    Url::parse(&format!("{base_str}{suffix}"))
        .map_err(|_| ProtocolError::InvalidInput("malformed connector path"))
}

pub(crate) fn bearer_headers(token: &AccessToken) -> Result<HeaderMap, ProtocolError> {
    let mut headers = HeaderMap::new();
    let value = http::HeaderValue::from_str(&format!("Bearer {}", token.expose()))
        .map_err(|_| ProtocolError::InvalidInput("invalid bearer header"))?;
    headers.insert(AUTHORIZATION, value);
    Ok(headers)
}
