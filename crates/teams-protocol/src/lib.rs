//! Standalone narrow Microsoft Teams Bot Connector, Microsoft Graph, Entra
//! Directory, Drive Files, and SharePoint Online selected-site REST client
//! over an injected single-attempt HTTP transport (ADRs 0010 and 0011).
//!
//! This crate intentionally depends on no host, configuration, logging,
//! broker, or domain-adapter crate so it can be extracted independently.

mod _activity;
mod _auth;
mod _connector;
mod _directory;
mod _files;
mod _graph;
mod _http;
mod _sharepoint;

pub use _activity::{
    ActivityAttachment, ActivitySender, ConnectorMediaAttachment, ConversationShape,
    DEFAULT_MAX_ACTIVITY_AGE, DEFAULT_MAX_ACTIVITY_FUTURE, PersonalFileAttachment,
    VerifiedActivity, VerifiedMessageActivity, matches_bot_id, render_graph_html_body,
    strip_bot_mentions_html, verify_activity,
};
pub use _auth::{
    AccessToken, BOT_CONNECTOR_ISSUER, BOT_FRAMEWORK_SCOPE, BOT_OPENID_CONFIG_URL, BotCredentials,
    BotTokenVerifier, GRAPH_SCOPE, MSTEAMS_ENDORSEMENT, SiteReaderCredentials, TokenAudience,
    TokenProvider, VerifiedBotToken,
};
pub use _connector::{
    ActivityReceipt, CardMention, ConnectorClient, DownloadedMedia, OutboundPayload,
    PROACTIVE_SERVICE_URL, TeamDetails, outbound_body_json_len,
};
pub use _directory::{
    DirectoryGroup, DirectoryMemberRef, DirectoryObjectType, DirectoryUser,
    MAX_CHECK_MEMBER_GROUPS_BATCH, RoleAssignment,
};
pub use _files::{DrivePermission, GraphDrive, GraphDriveItem, PermissionPrincipal, SharingLink};
pub use _graph::{
    ChannelHostedContentTarget, GRAPH_BASE_URL, GraphAppIdentityType, GraphAttachment,
    GraphChannel, GraphChannelMembership, GraphChatMessage, GraphClient, GraphHostedContentRef,
    GraphMention, GraphMessageAuthor, GraphMessageType, GraphPage, GraphRosterMember, GraphTeam,
};
pub use _http::{
    APPROVED_SHAREPOINT_HOST_SUFFIXES, Clock, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    MAX_CONTINUATION_PAGES, MAX_DISCOVERY_RESPONSE_BYTES, MAX_JSON_RESPONSE_BYTES, ProtocolError,
    RequestKind, TransportError, encode_segment, is_approved_sharepoint_host, is_guid, redact_url,
    service_urls_match, validate_graph_next_link, validate_id, validate_jwks_uri,
    validate_service_url, validate_sharepoint_next_link, validate_sharepoint_site_url,
    validate_tenant_storage_redirect,
};
pub use _sharepoint::{
    ConnectedGroupClaim, SharePointClient, SharePointPage, SiteGroupUser,
    parse_connected_group_claim,
};
