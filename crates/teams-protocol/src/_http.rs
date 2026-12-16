//! Injected single-attempt HTTP transport, bounded response policy, URL and
//! redirect origin confinement, and classified redacted protocol errors.

use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use http::HeaderMap;
use jiff::Timestamp;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::{Host, Url};

/// Injected wall-clock source for token expiry, key cache freshness, and
/// activity timestamp checks.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// Maximum bounded JSON response size for Microsoft metadata and API pages.
pub const MAX_JSON_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum bounded OpenID/JWKS document size.
pub const MAX_DISCOVERY_RESPONSE_BYTES: usize = 512 * 1024;

/// Maximum pages followed across any paginated Microsoft Graph or SharePoint read.
pub const MAX_CONTINUATION_PAGES: usize = 50;

/// RFC 3986 unreserved characters left unencoded inside a single path segment.
const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// HTTP method for a single-attempt wire request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// Logical operation classification exposed to the host meter and gate without
/// leaking secrets, query parameters, or message content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequestKind {
    Discovery,
    Jwks,
    TokenBot,
    TokenGraph,
    TokenSharePoint,
    ConnectorSend,
    ConnectorTyping,
    ConnectorTeamDetails,
    ConnectorAttachment,
    GraphChatMessages,
    GraphChannelMessage,
    GraphChannelReplies,
    GraphChatMembers,
    GraphChannelMembers,
    GraphChannelFilesFolder,
    GraphHostedContent,
    GraphDirectoryUser,
    GraphDirectoryGroup,
    GraphCheckMemberGroups,
    GraphRoleAssignments,
    GraphGroupMembers,
    GraphGroupOwners,
    GraphDrive,
    GraphDriveItem,
    GraphDrivePermissions,
    GraphDriveContent,
    TenantStorageDownload,
    SharePointSiteGroupUsers,
}

impl RequestKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Discovery => "discovery",
            Self::Jwks => "jwks",
            Self::TokenBot => "token.bot",
            Self::TokenGraph => "token.graph",
            Self::TokenSharePoint => "token.sharepoint",
            Self::ConnectorSend => "connector.send",
            Self::ConnectorTyping => "connector.typing",
            Self::ConnectorTeamDetails => "connector.team_details",
            Self::ConnectorAttachment => "connector.attachment",
            Self::GraphChatMessages => "graph.chat_messages",
            Self::GraphChannelMessage => "graph.channel_message",
            Self::GraphChannelReplies => "graph.channel_replies",
            Self::GraphChatMembers => "graph.chat_members",
            Self::GraphChannelMembers => "graph.channel_members",
            Self::GraphChannelFilesFolder => "graph.channel_files_folder",
            Self::GraphHostedContent => "graph.hosted_content",
            Self::GraphDirectoryUser => "graph.directory_user",
            Self::GraphDirectoryGroup => "graph.directory_group",
            Self::GraphCheckMemberGroups => "graph.check_member_groups",
            Self::GraphRoleAssignments => "graph.role_assignments",
            Self::GraphGroupMembers => "graph.group_members",
            Self::GraphGroupOwners => "graph.group_owners",
            Self::GraphDrive => "graph.drive",
            Self::GraphDriveItem => "graph.drive_item",
            Self::GraphDrivePermissions => "graph.drive_permissions",
            Self::GraphDriveContent => "graph.drive_content",
            Self::TenantStorageDownload => "storage.download",
            Self::SharePointSiteGroupUsers => "sharepoint.site_group_users",
        }
    }

    /// Whether the operation mutates remote state and cannot be replayed after
    /// an uncertain post-send transport failure.
    pub const fn is_write(self) -> bool {
        matches!(self, Self::ConnectorSend)
    }
}

/// One single-attempt HTTP request handed to [`HttpTransport`].
/// `Debug` redacts headers, body, and URL query/userinfo so bearer tokens,
/// assertions, and capability URLs never enter diagnostics.
#[derive(Clone)]
pub struct HttpRequest {
    pub kind: RequestKind,
    pub method: HttpMethod,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<Vec<u8>>,
    pub max_response_bytes: usize,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("kind", &self.kind)
            .field("method", &self.method)
            .field("url", &redact_url(&self.url))
            .field("body_len", &self.body.as_ref().map_or(0, Vec::len))
            .field("max_response_bytes", &self.max_response_bytes)
            .finish()
    }
}

/// Bounded HTTP response returned by [`HttpTransport`].
/// `Debug` omits raw body bytes and headers to avoid leaking tokens or payloads.
#[derive(Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// Low-level transport outcome from a single HTTP attempt.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// Failed before sending request bytes (DNS, TLS handshake, TCP connect).
    #[error("connection failed")]
    Connect,
    /// Timed out waiting for a response (request may have reached the peer).
    #[error("request timed out")]
    Timeout,
    /// Response body exceeded the caller's byte cap while streaming.
    #[error("response body exceeds {max_bytes} bytes")]
    BodyTooLarge { max_bytes: usize },
    /// Post-send I/O failure where peer processing outcome is unknown.
    #[error("uncertain transport failure")]
    Uncertain,
    /// Host outside-gate cooldown active; caller must treat as transient and wait.
    #[error("outside gate cooldown active")]
    GateWait { retry_after: Option<Duration> },
    /// Pre-send or client-side rejection with a sanitized static classification.
    #[error("transport rejected: {0}")]
    Rejected(&'static str),
}

/// Single-attempt, no-redirect HTTP capability injected by the host.
#[async_trait]
pub trait HttpTransport: Send + Sync {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, TransportError>;
}

/// Classified, redacted protocol error. Never carries raw error bodies, bearer
/// tokens, assertions, or capability URLs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("invalid configuration: {0}")]
    InvalidConfig(&'static str),
    #[error("invalid protocol input: {0}")]
    InvalidInput(&'static str),
    #[error("untrusted origin: {0}")]
    UntrustedOrigin(&'static str),
    #[error("authentication failed: {0}")]
    AuthFailed(&'static str),
    #[error("{operation} forbidden (HTTP {status})")]
    Forbidden {
        operation: &'static str,
        status: u16,
    },
    #[error("{operation} not found")]
    NotFound { operation: &'static str },
    #[error("{operation} rate limited")]
    RateLimited {
        operation: &'static str,
        retry_after: Option<Duration>,
    },
    #[error("{operation} temporarily unavailable")]
    Transient {
        operation: &'static str,
        status: Option<u16>,
        retry_after: Option<Duration>,
    },
    #[error("{operation} had an uncertain write outcome")]
    UncertainWrite { operation: &'static str },
    #[error("payload exceeds {max_bytes} bytes")]
    TooLarge { max_bytes: usize },
    #[error("{operation} response could not be decoded")]
    Decode { operation: &'static str },
    #[error("redirect rejected: {0}")]
    RedirectRejected(&'static str),
}

impl ProtocolError {
    /// Retry delay hint when Microsoft returned `Retry-After`.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RateLimited { retry_after, .. } | Self::Transient { retry_after, .. } => {
                *retry_after
            }
            _ => None,
        }
    }

    /// Whether this failure represents a temporary condition suitable for
    /// caller-owned retry/waiting rather than permanent refusal.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::RateLimited { .. } | Self::Transient { .. })
    }
}

/// Redact userinfo, query, and fragment from a URL for safe diagnostic formatting.
pub fn redact_url(url: &Url) -> String {
    let mut out = format!("{}://{}", url.scheme(), url.host_str().unwrap_or(""));
    if let Some(port) = url.port() {
        out.push_str(&format!(":{port}"));
    }
    out.push_str(url.path());
    out
}

/// Percent-encode a single non-empty path segment, rejecting empty or
/// traversal-only values.
pub fn encode_segment(segment: &str) -> Result<String, ProtocolError> {
    if segment.is_empty() || segment == "." || segment == ".." {
        return Err(ProtocolError::InvalidInput(
            "empty or traversal path segment",
        ));
    }
    Ok(utf8_percent_encode(segment, PATH_SEGMENT_ENCODE_SET).to_string())
}

/// Validate a non-empty identifier (GUID or tenant/app/object ID) free of
/// whitespace, slashes, query, or fragment characters.
pub fn validate_id<'a>(value: &'a str, label: &'static str) -> Result<&'a str, ProtocolError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed != value
        || trimmed.len() > 256
        || trimmed.bytes().any(|b| {
            b.is_ascii_control()
                || b.is_ascii_whitespace()
                || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'%')
        })
    {
        return Err(ProtocolError::InvalidInput(label));
    }
    Ok(trimmed)
}

/// Validate a GUID string (`8-4-4-4-12` hex digits).
pub fn is_guid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Parse an HTTP `Retry-After` header as either integer seconds or an HTTP date.
pub fn parse_retry_after(headers: &HeaderMap, now: Timestamp) -> Option<Duration> {
    let raw = headers
        .get(http::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(seconds) = raw.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = httpdate::parse_http_date(raw).ok()?;
    let target = Timestamp::try_from(date).ok()?;
    let delta = target.duration_since(now);
    let secs = delta.as_secs().max(0) as u64;
    Some(Duration::from_secs(secs))
}

/// Reject IP literals (including private, loopback, link-local) and require a
/// lowercase DNS hostname on HTTPS without credentials or fragment.
fn parse_strict_https(raw: &str, allow_query: bool) -> Result<(Url, String), ProtocolError> {
    let url = Url::parse(raw).map_err(|_| ProtocolError::UntrustedOrigin("malformed URL"))?;
    if url.scheme() != "https" {
        return Err(ProtocolError::UntrustedOrigin("non-HTTPS scheme"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ProtocolError::UntrustedOrigin("credentials in URL"));
    }
    if url.fragment().is_some() {
        return Err(ProtocolError::UntrustedOrigin("fragment in URL"));
    }
    if !allow_query && url.query().is_some() {
        return Err(ProtocolError::UntrustedOrigin("unexpected query in URL"));
    }
    if let Some(port) = url.port()
        && port != 443
    {
        return Err(ProtocolError::UntrustedOrigin("non-default HTTPS port"));
    }
    let host = match url.host() {
        Some(Host::Domain(domain)) => {
            let lower = domain.to_ascii_lowercase();
            if lower.is_empty()
                || lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
                || lower.parse::<IpAddr>().is_ok()
            {
                return Err(ProtocolError::UntrustedOrigin("non-public host"));
            }
            lower
        }
        Some(Host::Ipv4(_) | Host::Ipv6(_)) | None => {
            return Err(ProtocolError::UntrustedOrigin("IP literal or missing host"));
        }
    };
    Ok((url, host))
}

fn host_matches_suffix(host: &str, suffix: &str) -> bool {
    host == suffix
        || (host.len() > suffix.len()
            && host.ends_with(suffix)
            && host.as_bytes()[host.len() - suffix.len() - 1] == b'.')
}

/// Normalize and validate an approved Microsoft Teams Bot Connector service URL.
/// Rejects non-HTTPS, credentials, query, fragment, IP literals, and non-Teams
/// origins.
pub fn validate_service_url(raw: &str) -> Result<Url, ProtocolError> {
    let (mut url, host) = parse_strict_https(raw, false)?;
    let approved = host == "smba.trafficmanager.net"
        || host_matches_suffix(&host, "smba.trafficmanager.net")
        || host_matches_suffix(&host, "botframework.com")
        || host_matches_suffix(&host, "teams.microsoft.com")
        || host_matches_suffix(&host, "botframework.us")
        || host_matches_suffix(&host, "botframework.azure.us");
    if !approved {
        return Err(ProtocolError::UntrustedOrigin(
            "service URL outside approved Teams origins",
        ));
    }
    let trimmed = url.path().trim_end_matches('/').to_owned();
    url.set_path(&trimmed);
    Ok(url)
}

/// Compare two validated service URLs for canonical equality (scheme, host,
/// default port, normalized path without trailing slash).
pub fn service_urls_match(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str()
            .zip(b.host_str())
            .is_some_and(|(x, y)| x.eq_ignore_ascii_case(y))
        && a.port_or_known_default() == b.port_or_known_default()
        && a.path().trim_end_matches('/') == b.path().trim_end_matches('/')
}

/// Validate that a Bot Framework OpenID `jwks_uri` stays on Microsoft's
/// approved HTTPS key host.
pub fn validate_jwks_uri(raw: &str) -> Result<Url, ProtocolError> {
    let (url, host) = parse_strict_https(raw, false)?;
    if host != "login.botframework.com" {
        return Err(ProtocolError::UntrustedOrigin(
            "JWKS URI outside login.botframework.com",
        ));
    }
    Ok(url)
}

/// Validate a Microsoft Graph `odata.nextLink` continuation URL so paging
/// cannot escape `https://graph.microsoft.com` or its expected resource path.
pub fn validate_graph_next_link(
    raw: &str,
    expected_path_prefix: &str,
) -> Result<Url, ProtocolError> {
    let (url, host) = parse_strict_https(raw, true)?;
    if host != "graph.microsoft.com" {
        return Err(ProtocolError::UntrustedOrigin(
            "Graph continuation outside graph.microsoft.com",
        ));
    }
    if !url.path().starts_with(expected_path_prefix) {
        return Err(ProtocolError::UntrustedOrigin(
            "Graph continuation escaped expected resource path",
        ));
    }
    Ok(url)
}

/// Validate a SharePoint tenant site URL (`https://<tenant>.sharepoint.com/...`)
/// and confirm it belongs to the configured tenant SharePoint origin.
pub fn validate_sharepoint_site_url(
    raw: &str,
    expected_origin_host: &str,
) -> Result<Url, ProtocolError> {
    let (mut url, host) = parse_strict_https(raw, false)?;
    let expected = expected_origin_host.trim().to_ascii_lowercase();
    if expected.is_empty() || host != expected {
        return Err(ProtocolError::UntrustedOrigin(
            "SharePoint site URL outside pinned tenant origin",
        ));
    }
    if !is_approved_sharepoint_host(&host) {
        return Err(ProtocolError::UntrustedOrigin(
            "SharePoint host outside approved Microsoft SharePoint suffixes",
        ));
    }
    let trimmed = url.path().trim_end_matches('/').to_owned();
    url.set_path(&trimmed);
    Ok(url)
}

/// Validate a SharePoint `odata.nextLink` stays on the pinned site URL and
/// `_api/web/sitegroups` path.
pub fn validate_sharepoint_next_link(raw: &str, site_url: &Url) -> Result<Url, ProtocolError> {
    let (url, host) = parse_strict_https(raw, true)?;
    let expected_host = site_url
        .host_str()
        .ok_or(ProtocolError::UntrustedOrigin("missing site host"))?;
    if !host.eq_ignore_ascii_case(expected_host) {
        return Err(ProtocolError::UntrustedOrigin(
            "SharePoint continuation escaped pinned site host",
        ));
    }
    let expected_prefix = format!(
        "{}/_api/web/sitegroups",
        site_url.path().trim_end_matches('/')
    );
    if !url.path().starts_with(&expected_prefix) {
        return Err(ProtocolError::UntrustedOrigin(
            "SharePoint continuation escaped sitegroups path",
        ));
    }
    Ok(url)
}

/// Whether `host` is a Microsoft SharePoint Online host suffix.
pub fn is_approved_sharepoint_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    host_matches_suffix(&lower, "sharepoint.com")
        || host_matches_suffix(&lower, "sharepoint-df.com")
        || host_matches_suffix(&lower, "sharepoint.us")
        || host_matches_suffix(&lower, "sharepoint.de")
}

/// Validate a single Graph-issued redirect `Location` for drive item content.
/// Requires HTTPS, no credentials/fragment, no IP literals, and host matching
/// an explicitly allowed tenant storage origin (such as `<tenant>.sharepoint.com`
/// or `<tenant>-my.sharepoint.com`, plus Microsoft's documented OneDrive/SPO
/// storage CDN suffix when explicitly allowed by the caller).
pub fn validate_tenant_storage_redirect(
    raw: &str,
    allowed_hosts: &[String],
) -> Result<Url, ProtocolError> {
    let (url, host) = parse_strict_https(raw, true)?;
    let permitted = allowed_hosts.iter().any(|allowed| {
        let candidate = allowed.trim().to_ascii_lowercase();
        if let Some(suffix) = candidate.strip_prefix("*.") {
            host_matches_suffix(&host, suffix) && host != suffix
        } else {
            host == candidate
        }
    });
    if !permitted {
        return Err(ProtocolError::RedirectRejected(
            "redirect destination outside approved tenant storage origins",
        ));
    }
    Ok(url)
}

/// Map a transport error and operation classification into [`ProtocolError`].
/// Write operations map post-send uncertainty to [`ProtocolError::UncertainWrite`].
pub fn map_transport_error(kind: RequestKind, err: TransportError) -> ProtocolError {
    let operation = kind.as_str();
    match err {
        TransportError::BodyTooLarge { max_bytes } => ProtocolError::TooLarge { max_bytes },
        TransportError::Timeout | TransportError::Uncertain if kind.is_write() => {
            ProtocolError::UncertainWrite { operation }
        }
        TransportError::Connect | TransportError::Timeout | TransportError::Uncertain => {
            ProtocolError::Transient {
                operation,
                status: None,
                retry_after: None,
            }
        }
        TransportError::GateWait { retry_after } => ProtocolError::RateLimited {
            operation,
            retry_after,
        },
        TransportError::Rejected(reason) => ProtocolError::InvalidInput(reason),
    }
}

/// Map an unsuccessful HTTP status into a classified [`ProtocolError`] without
/// copying raw provider error bodies.
pub fn map_http_status(
    kind: RequestKind,
    status: u16,
    headers: &HeaderMap,
    now: Timestamp,
) -> ProtocolError {
    let operation = kind.as_str();
    let retry_after = parse_retry_after(headers, now);
    match status {
        401 => ProtocolError::AuthFailed(operation),
        403 => ProtocolError::Forbidden { operation, status },
        404 => ProtocolError::NotFound { operation },
        429 => ProtocolError::RateLimited {
            operation,
            retry_after,
        },
        408 | 500..=599 => ProtocolError::Transient {
            operation,
            status: Some(status),
            retry_after,
        },
        _ => ProtocolError::Forbidden { operation, status },
    }
}
