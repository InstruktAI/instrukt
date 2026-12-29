//! Microsoft Graph Teams messaging, roster, channel filesFolder, and hosted
//! content client (`https://graph.microsoft.com/v1.0/...`).

use std::sync::Arc;

use http::header::CONTENT_TYPE;
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::_auth::{BotCredentials, TokenAudience, TokenProvider};
use crate::_connector::{DownloadedMedia, bearer_headers};
use crate::_http::{
    HttpMethod, HttpRequest, HttpTransport, MAX_JSON_RESPONSE_BYTES, ProtocolError, RequestKind,
    encode_segment, map_http_status, map_transport_error, validate_graph_next_link, validate_id,
};

/// Fixed Microsoft Graph v1.0 base origin.
pub const GRAPH_BASE_URL: &str = "https://graph.microsoft.com/v1.0";

/// One page of Microsoft Graph items plus an optional validated `odata.nextLink`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphPage<T> {
    pub items: Vec<T>,
    pub next_link: Option<String>,
}

/// Typed Graph Teams message type (`messageType`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphMessageType {
    Message,
    Other(String),
}

impl GraphMessageType {
    fn from_wire(raw: Option<String>) -> Self {
        match raw.as_deref() {
            Some(s) if s.eq_ignore_ascii_case("message") => Self::Message,
            Some(s) => Self::Other(s.to_owned()),
            None => Self::Other(String::new()),
        }
    }
}

/// Typed Graph Teams application identity kind (`applicationIdentityType`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphAppIdentityType {
    Bot,
    Other(String),
}

impl GraphAppIdentityType {
    fn from_wire(raw: String) -> Self {
        if raw.eq_ignore_ascii_case("bot") {
            Self::Bot
        } else {
            Self::Other(raw)
        }
    }
}

/// Author identity on a Graph Teams message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphMessageAuthor {
    User {
        id: String,
        display_name: Option<String>,
    },
    Application {
        id: String,
        display_name: Option<String>,
        identity_type: Option<GraphAppIdentityType>,
    },
    Unknown,
}

/// Mention entry on a Graph Teams message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphMention {
    pub id: i64,
    pub mention_text: Option<String>,
    pub user_id: Option<String>,
    pub application_id: Option<String>,
    pub application_identity_type: Option<GraphAppIdentityType>,
}

/// Parsed top-level attachment fact on a Graph Teams message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphAttachment {
    /// Stored OneDrive / SharePoint document reference (`contentType == "reference"`).
    Reference {
        id: String,
        name: String,
        content_url: Option<String>,
    },
    /// Adaptive Card attachment with extracted `TextBlock` element IDs/text
    /// (for session authorship markers) and top-level non-`TextBlock` element
    /// IDs (`RichTextBlock`, `Container`) used by platform transcript cards.
    AdaptiveCard {
        id: Option<String>,
        text_block_ids: Vec<String>,
        text_blocks: Vec<String>,
        element_ids: Vec<String>,
    },
    /// Other non-file attachment (cards, links, unsupported types).
    Other {
        id: Option<String>,
        content_type: Option<String>,
    },
}

/// Hosted content reference on a Graph Teams message (`hostedContents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphHostedContentRef {
    pub id: String,
    pub content_type: Option<String>,
}

/// Typed Graph Teams chat or channel message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphChatMessage {
    pub id: String,
    pub reply_to_id: Option<String>,
    pub message_type: GraphMessageType,
    pub created_at: Option<Timestamp>,
    /// When its writer last edited it (`lastEditedDateTime`).
    pub last_edited_at: Option<Timestamp>,
    pub deleted: bool,
    pub tenant_id: Option<String>,
    pub chat_id: Option<String>,
    pub channel_team_id: Option<String>,
    pub channel_id: Option<String>,
    pub from: GraphMessageAuthor,
    pub body_content_type: String,
    pub body_content: String,
    pub mentions: Vec<GraphMention>,
    pub attachments: Vec<GraphAttachment>,
    pub hosted_contents: Vec<GraphHostedContentRef>,
}

/// One member in a Teams chat or channel roster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRosterMember {
    pub id: Option<String>,
    pub user_id: Option<String>,
    pub tenant_id: Option<String>,
    pub display_name: Option<String>,
    pub roles: Vec<String>,
}

/// One team of the tenant, named by its Entra group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphTeam {
    pub id: String,
    pub display_name: String,
}

/// Who a channel is open to by its `membershipType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphChannelMembership {
    /// Every member of the team.
    Standard,
    /// Its own members: a private or shared channel, or a type Graph does not
    /// name to this client.
    Restricted,
}

/// One channel of a team.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphChannel {
    pub id: String,
    pub display_name: String,
    pub membership: GraphChannelMembership,
    pub archived: bool,
}

/// Target address of a message-bound channel hosted content item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelHostedContentTarget<'a> {
    pub team_aad_group_id: &'a str,
    pub channel_id: &'a str,
    pub root_message_id: &'a str,
    pub reply_id: Option<&'a str>,
    pub hosted_content_id: &'a str,
}

/// Microsoft Graph client shared by Teams messaging, directory, and file modules.
pub struct GraphClient {
    pub(crate) transport: Arc<dyn HttpTransport>,
    pub(crate) tokens: Arc<TokenProvider>,
}

impl GraphClient {
    pub fn new(transport: Arc<dyn HttpTransport>, tokens: Arc<TokenProvider>) -> Self {
        Self { transport, tokens }
    }

    /// List one page of the tenant's teams (`GET /v1.0/groups` filtered to the
    /// groups that have one). It says nothing about where this app is installed.
    pub async fn list_teams_page(
        &self,
        creds: &BotCredentials,
        next_link: Option<&str>,
    ) -> Result<GraphPage<GraphTeam>, ProtocolError> {
        let expected_prefix = "/v1.0/groups";
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, expected_prefix)?,
            None => {
                let mut url = Url::parse(&format!("{GRAPH_BASE_URL}/groups"))
                    .map_err(|_| ProtocolError::InvalidInput("teams URL"))?;
                url.query_pairs_mut()
                    .append_pair("$filter", "resourceProvisioningOptions/Any(x:x eq 'Team')")
                    .append_pair("$select", "id,displayName")
                    .append_pair("$top", "999");
                url
            }
        };
        let raw: RawGraphList<RawNamed> =
            self.get_json(creds, RequestKind::GraphTeams, url).await?;
        let next_link = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw
                .value
                .into_iter()
                .filter_map(|team| {
                    Some(GraphTeam {
                        id: team.id?,
                        display_name: team.display_name?,
                    })
                })
                .collect(),
            next_link,
        })
    }

    /// List one page of a team's channels
    /// (`GET /v1.0/teams/{team_id}/channels`). Forbidden where this app is not
    /// installed with the consent to read them.
    pub async fn list_channels_page(
        &self,
        creds: &BotCredentials,
        team_aad_group_id: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<GraphChannel>, ProtocolError> {
        let team_seg = encode_segment(validate_id(team_aad_group_id, "team aadGroupId")?)?;
        let expected_prefix = format!("/v1.0/teams/{team_seg}/channels");
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, &expected_prefix)?,
            None => Url::parse(&format!(
                "{GRAPH_BASE_URL}/teams/{team_seg}/channels?$select=id,displayName,membershipType,isArchived"
            ))
            .map_err(|_| ProtocolError::InvalidInput("channels URL"))?,
        };
        let raw: RawGraphList<RawNamed> = self
            .get_json(creds, RequestKind::GraphChannels, url)
            .await?;
        let next_link = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, &expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw
                .value
                .into_iter()
                .filter_map(|channel| {
                    Some(GraphChannel {
                        id: channel.id?,
                        display_name: channel.display_name?,
                        membership: match channel.membership_type.as_deref() {
                            Some("standard") => GraphChannelMembership::Standard,
                            _ => GraphChannelMembership::Restricted,
                        },
                        archived: channel.is_archived.unwrap_or(false),
                    })
                })
                .collect(),
            next_link,
        })
    }

    /// Fetch one page of chat messages ordered newest-first
    /// (`GET /v1.0/chats/{chat_id}/messages?$top={top}&$orderby=createdDateTime desc`).
    pub async fn list_chat_messages_page(
        &self,
        creds: &BotCredentials,
        chat_id: &str,
        top: usize,
        next_link: Option<&str>,
    ) -> Result<GraphPage<GraphChatMessage>, ProtocolError> {
        let chat_seg = encode_segment(chat_id)?;
        let expected_prefix = format!("/v1.0/chats/{chat_seg}/messages");
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, &expected_prefix)?,
            None => Url::parse(&format!(
                "{GRAPH_BASE_URL}/chats/{chat_seg}/messages?$top={}&$orderby=createdDateTime%20desc",
                top.clamp(1, 50)
            ))
            .map_err(|_| ProtocolError::InvalidInput("chat messages URL"))?,
        };
        let raw: RawGraphList<RawChatMessage> = self
            .get_json(creds, RequestKind::GraphChatMessages, url)
            .await?;
        let next = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, &expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw.value.into_iter().map(parse_chat_message).collect(),
            next_link: next,
        })
    }

    /// Fetch a channel thread root message (`GET /v1.0/teams/{team_id}/channels/{channel_id}/messages/{message_id}`).
    pub async fn get_channel_message(
        &self,
        creds: &BotCredentials,
        team_aad_group_id: &str,
        channel_id: &str,
        message_id: &str,
    ) -> Result<GraphChatMessage, ProtocolError> {
        let team_seg = encode_segment(validate_id(team_aad_group_id, "team aadGroupId")?)?;
        let chan_seg = encode_segment(channel_id)?;
        let msg_seg = encode_segment(message_id)?;
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/teams/{team_seg}/channels/{chan_seg}/messages/{msg_seg}"
        ))
        .map_err(|_| ProtocolError::InvalidInput("channel message URL"))?;
        let raw: RawChatMessage = self
            .get_json(creds, RequestKind::GraphChannelMessage, url)
            .await?;
        Ok(parse_chat_message(raw))
    }

    /// Fetch the first page of a channel's root messages
    /// (`GET /v1.0/teams/{team_id}/channels/{channel_id}/messages?$top={top}`),
    /// which Graph orders by the latest change in each thread.
    pub async fn list_channel_messages(
        &self,
        creds: &BotCredentials,
        team_aad_group_id: &str,
        channel_id: &str,
        top: usize,
    ) -> Result<Vec<GraphChatMessage>, ProtocolError> {
        let team_seg = encode_segment(validate_id(team_aad_group_id, "team aadGroupId")?)?;
        let chan_seg = encode_segment(channel_id)?;
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/teams/{team_seg}/channels/{chan_seg}/messages?$top={}",
            top.clamp(1, 50)
        ))
        .map_err(|_| ProtocolError::InvalidInput("channel messages URL"))?;
        let raw: RawGraphList<RawChatMessage> = self
            .get_json(creds, RequestKind::GraphChannelMessages, url)
            .await?;
        Ok(raw.value.into_iter().map(parse_chat_message).collect())
    }

    /// Fetch one page of replies within a single channel thread
    /// (`GET /v1.0/teams/{team_id}/channels/{channel_id}/messages/{root_id}/replies`).
    pub async fn list_channel_replies_page(
        &self,
        creds: &BotCredentials,
        team_aad_group_id: &str,
        channel_id: &str,
        root_message_id: &str,
        top: usize,
        next_link: Option<&str>,
    ) -> Result<GraphPage<GraphChatMessage>, ProtocolError> {
        let team_seg = encode_segment(validate_id(team_aad_group_id, "team aadGroupId")?)?;
        let chan_seg = encode_segment(channel_id)?;
        let root_seg = encode_segment(root_message_id)?;
        let expected_prefix =
            format!("/v1.0/teams/{team_seg}/channels/{chan_seg}/messages/{root_seg}/replies");
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, &expected_prefix)?,
            None => Url::parse(&format!(
                "{GRAPH_BASE_URL}/teams/{team_seg}/channels/{chan_seg}/messages/{root_seg}/replies?$top={}",
                top.clamp(1, 50)
            ))
            .map_err(|_| ProtocolError::InvalidInput("channel replies URL"))?,
        };
        let raw: RawGraphList<RawChatMessage> = self
            .get_json(creds, RequestKind::GraphChannelReplies, url)
            .await?;
        let next = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, &expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw.value.into_iter().map(parse_chat_message).collect(),
            next_link: next,
        })
    }

    /// Fetch one page of chat roster members (`GET /v1.0/chats/{chat_id}/members`).
    pub async fn list_chat_members_page(
        &self,
        creds: &BotCredentials,
        chat_id: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<GraphRosterMember>, ProtocolError> {
        let chat_seg = encode_segment(chat_id)?;
        let expected_prefix = format!("/v1.0/chats/{chat_seg}/members");
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, &expected_prefix)?,
            None => Url::parse(&format!("{GRAPH_BASE_URL}/chats/{chat_seg}/members"))
                .map_err(|_| ProtocolError::InvalidInput("chat members URL"))?,
        };
        let raw: RawGraphList<RawRosterMember> = self
            .get_json(creds, RequestKind::GraphChatMembers, url)
            .await?;
        let next = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, &expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw.value.into_iter().map(parse_roster_member).collect(),
            next_link: next,
        })
    }

    /// Fetch one page of channel roster members (`GET /v1.0/teams/{team_id}/channels/{channel_id}/members`).
    pub async fn list_channel_members_page(
        &self,
        creds: &BotCredentials,
        team_aad_group_id: &str,
        channel_id: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<GraphRosterMember>, ProtocolError> {
        let team_seg = encode_segment(validate_id(team_aad_group_id, "team aadGroupId")?)?;
        let chan_seg = encode_segment(channel_id)?;
        let expected_prefix = format!("/v1.0/teams/{team_seg}/channels/{chan_seg}/members");
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, &expected_prefix)?,
            None => Url::parse(&format!(
                "{GRAPH_BASE_URL}/teams/{team_seg}/channels/{chan_seg}/members"
            ))
            .map_err(|_| ProtocolError::InvalidInput("channel members URL"))?,
        };
        let raw: RawGraphList<RawRosterMember> = self
            .get_json(creds, RequestKind::GraphChannelMembers, url)
            .await?;
        let next = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, &expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw.value.into_iter().map(parse_roster_member).collect(),
            next_link: next,
        })
    }

    /// Download message-bound channel hosted content (`$value`) under `max_bytes`.
    pub async fn get_channel_hosted_content(
        &self,
        creds: &BotCredentials,
        target: ChannelHostedContentTarget<'_>,
        max_bytes: usize,
    ) -> Result<DownloadedMedia, ProtocolError> {
        let team_seg = encode_segment(validate_id(target.team_aad_group_id, "team aadGroupId")?)?;
        let chan_seg = encode_segment(target.channel_id)?;
        let root_seg = encode_segment(target.root_message_id)?;
        let hosted_seg =
            encode_segment(validate_id(target.hosted_content_id, "hosted content id")?)?;
        let path = match target.reply_id {
            Some(reply) if reply != target.root_message_id => {
                let reply_seg = encode_segment(reply)?;
                format!(
                    "{GRAPH_BASE_URL}/teams/{team_seg}/channels/{chan_seg}/messages/{root_seg}/replies/{reply_seg}/hostedContents/{hosted_seg}/$value"
                )
            }
            _ => format!(
                "{GRAPH_BASE_URL}/teams/{team_seg}/channels/{chan_seg}/messages/{root_seg}/hostedContents/{hosted_seg}/$value"
            ),
        };
        let url =
            Url::parse(&path).map_err(|_| ProtocolError::InvalidInput("hosted content URL"))?;
        let token = self.tokens.bot_token(creds, TokenAudience::Graph).await?;
        let resp = self
            .transport
            .send(HttpRequest {
                kind: RequestKind::GraphHostedContent,
                method: HttpMethod::Get,
                url,
                headers: bearer_headers(&token)?,
                body: None,
                max_response_bytes: max_bytes,
            })
            .await
            .map_err(|e| map_transport_error(RequestKind::GraphHostedContent, e))?;
        if resp.status != 200 {
            return Err(map_http_status(
                RequestKind::GraphHostedContent,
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

    pub(crate) async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        creds: &BotCredentials,
        kind: RequestKind,
        url: Url,
    ) -> Result<T, ProtocolError> {
        let token = self.tokens.bot_token(creds, TokenAudience::Graph).await?;
        let resp = self
            .transport
            .send(HttpRequest {
                kind,
                method: HttpMethod::Get,
                url,
                headers: bearer_headers(&token)?,
                body: None,
                max_response_bytes: MAX_JSON_RESPONSE_BYTES,
            })
            .await
            .map_err(|e| map_transport_error(kind, e))?;
        if resp.status != 200 {
            return Err(map_http_status(kind, resp.status));
        }
        serde_json::from_slice(&resp.body).map_err(|_| ProtocolError::Decode {
            operation: kind.as_str(),
        })
    }

    pub(crate) async fn get_json_optional<T: for<'de> Deserialize<'de>>(
        &self,
        creds: &BotCredentials,
        kind: RequestKind,
        url: Url,
    ) -> Result<Option<T>, ProtocolError> {
        match self.get_json(creds, kind, url).await {
            Ok(v) => Ok(Some(v)),
            Err(ProtocolError::NotFound { .. }) => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub(crate) async fn post_json<T: for<'de> Deserialize<'de>>(
        &self,
        creds: &BotCredentials,
        kind: RequestKind,
        url: Url,
        payload: &Value,
    ) -> Result<T, ProtocolError> {
        let token = self.tokens.bot_token(creds, TokenAudience::Graph).await?;
        let body = serde_json::to_vec(payload)
            .map_err(|_| ProtocolError::InvalidInput("Graph request serialization failed"))?;
        let mut headers = bearer_headers(&token)?;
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
                body: Some(body),
                max_response_bytes: MAX_JSON_RESPONSE_BYTES,
            })
            .await
            .map_err(|e| map_transport_error(kind, e))?;
        if resp.status != 200 {
            return Err(map_http_status(kind, resp.status));
        }
        serde_json::from_slice(&resp.body).map_err(|_| ProtocolError::Decode {
            operation: kind.as_str(),
        })
    }
}

#[derive(Deserialize)]
pub(crate) struct RawGraphList<T> {
    /// Always present in a Graph collection. An answer without it is not an
    /// empty collection.
    pub(crate) value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    pub(crate) next_link: Option<String>,
}

#[derive(Deserialize)]
struct RawNamed {
    id: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "membershipType")]
    membership_type: Option<String>,
    #[serde(rename = "isArchived")]
    is_archived: Option<bool>,
}

#[derive(Deserialize)]
struct RawChatMessage {
    id: Option<String>,
    #[serde(rename = "replyToId")]
    reply_to_id: Option<String>,
    #[serde(rename = "messageType")]
    message_type: Option<String>,
    #[serde(rename = "createdDateTime")]
    created_date_time: Option<String>,
    #[serde(rename = "lastEditedDateTime")]
    last_edited_date_time: Option<String>,
    #[serde(rename = "deletedDateTime")]
    deleted_date_time: Option<String>,
    #[serde(rename = "chatId")]
    chat_id: Option<String>,
    #[serde(rename = "channelIdentity")]
    channel_identity: Option<RawChannelIdentity>,
    from: Option<RawFrom>,
    body: Option<RawBody>,
    #[serde(default)]
    mentions: Vec<RawMention>,
    #[serde(default)]
    attachments: Vec<RawGraphAttachment>,
    #[serde(default, rename = "hostedContents")]
    hosted_contents: Vec<RawHostedContent>,
}

#[derive(Deserialize)]
struct RawChannelIdentity {
    #[serde(rename = "teamId")]
    team_id: Option<String>,
    #[serde(rename = "channelId")]
    channel_id: Option<String>,
}

#[derive(Deserialize)]
struct RawFrom {
    user: Option<RawIdentity>,
    application: Option<RawIdentity>,
}

#[derive(Deserialize)]
struct RawIdentity {
    id: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "applicationIdentityType")]
    application_identity_type: Option<String>,
}

#[derive(Deserialize)]
struct RawBody {
    #[serde(rename = "contentType")]
    content_type: Option<String>,
    content: Option<String>,
}

#[derive(Deserialize)]
struct RawMention {
    id: Option<i64>,
    #[serde(rename = "mentionText")]
    mention_text: Option<String>,
    mentioned: Option<RawFrom>,
}

#[derive(Deserialize)]
struct RawGraphAttachment {
    id: Option<String>,
    #[serde(rename = "contentType")]
    content_type: Option<String>,
    #[serde(rename = "contentUrl")]
    content_url: Option<String>,
    name: Option<String>,
    content: Option<String>,
}

#[derive(Deserialize)]
struct RawHostedContent {
    id: Option<String>,
    #[serde(rename = "contentType")]
    content_type: Option<String>,
}

#[derive(Deserialize)]
struct RawRosterMember {
    id: Option<String>,
    #[serde(rename = "userId")]
    user_id: Option<String>,
    #[serde(rename = "tenantId")]
    tenant_id: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(default)]
    roles: Vec<String>,
}

fn parse_chat_message(raw: RawChatMessage) -> GraphChatMessage {
    let mut tenant_id = None;
    let from = match raw.from {
        Some(f) if f.application.is_some() => {
            let app = f.application.unwrap_or(RawIdentity {
                id: None,
                display_name: None,
                tenant_id: None,
                application_identity_type: None,
            });
            tenant_id = app.tenant_id;
            match app.id {
                Some(id) if !id.trim().is_empty() => GraphMessageAuthor::Application {
                    id,
                    display_name: app.display_name,
                    identity_type: app
                        .application_identity_type
                        .map(GraphAppIdentityType::from_wire),
                },
                _ => GraphMessageAuthor::Unknown,
            }
        }
        Some(f) if f.user.is_some() => {
            let user = f.user.unwrap_or(RawIdentity {
                id: None,
                display_name: None,
                tenant_id: None,
                application_identity_type: None,
            });
            tenant_id = user.tenant_id;
            match user.id {
                Some(id) if !id.trim().is_empty() => GraphMessageAuthor::User {
                    id,
                    display_name: user.display_name,
                },
                _ => GraphMessageAuthor::Unknown,
            }
        }
        _ => GraphMessageAuthor::Unknown,
    };

    let time = |raw: Option<String>| raw.and_then(|s| s.parse::<Timestamp>().ok());
    let created_at = time(raw.created_date_time);
    let last_edited_at = time(raw.last_edited_date_time);

    let (body_content_type, body_content) = match raw.body {
        Some(b) => (
            b.content_type.unwrap_or_else(|| "text".to_owned()),
            b.content.unwrap_or_default(),
        ),
        None => ("text".to_owned(), String::new()),
    };

    let mentions = raw
        .mentions
        .into_iter()
        .filter_map(|m| {
            let id = m.id?;
            let (user_id, application_id, application_identity_type) = match m.mentioned {
                Some(mentioned) => (
                    mentioned.user.and_then(|u| u.id),
                    mentioned.application.as_ref().and_then(|a| a.id.clone()),
                    mentioned
                        .application
                        .and_then(|a| a.application_identity_type)
                        .map(GraphAppIdentityType::from_wire),
                ),
                None => (None, None, None),
            };
            Some(GraphMention {
                id,
                mention_text: m.mention_text,
                user_id,
                application_id,
                application_identity_type,
            })
        })
        .collect();

    let attachments = raw
        .attachments
        .into_iter()
        .map(parse_graph_attachment)
        .collect();

    let hosted_contents = raw
        .hosted_contents
        .into_iter()
        .filter_map(|hc| {
            let id = hc.id.filter(|s| !s.trim().is_empty())?;
            Some(GraphHostedContentRef {
                id,
                content_type: hc.content_type,
            })
        })
        .collect();

    GraphChatMessage {
        id: raw.id.unwrap_or_default(),
        reply_to_id: raw.reply_to_id,
        message_type: GraphMessageType::from_wire(raw.message_type),
        created_at,
        last_edited_at,
        deleted: raw.deleted_date_time.is_some(),
        tenant_id,
        chat_id: raw.chat_id,
        channel_team_id: raw
            .channel_identity
            .as_ref()
            .and_then(|c| c.team_id.clone()),
        channel_id: raw.channel_identity.and_then(|c| c.channel_id),
        from,
        body_content_type,
        body_content,
        mentions,
        attachments,
        hosted_contents,
    }
}

fn parse_graph_attachment(raw: RawGraphAttachment) -> GraphAttachment {
    let ct = raw.content_type.as_deref().unwrap_or("");
    if ct.eq_ignore_ascii_case("reference") {
        let id = raw.id.unwrap_or_default();
        let name = raw
            .name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "attachment".to_owned());
        GraphAttachment::Reference {
            id,
            name,
            content_url: raw.content_url,
        }
    } else if ct.eq_ignore_ascii_case("application/vnd.microsoft.card.adaptive") {
        let (text_block_ids, text_blocks, element_ids) = raw
            .content
            .as_deref()
            .map(extract_adaptive_card_elements)
            .unwrap_or_default();
        GraphAttachment::AdaptiveCard {
            id: raw.id,
            text_block_ids,
            text_blocks,
            element_ids,
        }
    } else {
        GraphAttachment::Other {
            id: raw.id,
            content_type: raw.content_type,
        }
    }
}

fn extract_adaptive_card_elements(content_json: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let Ok(val) = serde_json::from_str::<Value>(content_json) else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let mut text_block_ids = Vec::new();
    let mut text_blocks = Vec::new();
    let mut element_ids = Vec::new();
    if let Some(body) = val.get("body").and_then(Value::as_array) {
        for elem in body {
            let elem_type = elem.get("type").and_then(Value::as_str).unwrap_or("");
            let id = elem
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty());
            if elem_type.eq_ignore_ascii_case("TextBlock") {
                if let Some(id) = id {
                    text_block_ids.push(id.to_owned());
                }
                if let Some(text) = elem.get("text").and_then(Value::as_str) {
                    text_blocks.push(text.to_owned());
                }
            } else if (elem_type.eq_ignore_ascii_case("RichTextBlock")
                || elem_type.eq_ignore_ascii_case("Container"))
                && let Some(id) = id
            {
                element_ids.push(id.to_owned());
            }
        }
    }
    (text_block_ids, text_blocks, element_ids)
}

fn parse_roster_member(raw: RawRosterMember) -> GraphRosterMember {
    GraphRosterMember {
        id: raw.id,
        user_id: raw.user_id,
        tenant_id: raw.tenant_id,
        display_name: raw.display_name,
        roles: raw.roles,
    }
}
