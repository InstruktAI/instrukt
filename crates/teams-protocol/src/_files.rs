//! Microsoft Graph Drive, DriveItem metadata, effective permissions, and
//! bounded single-redirect content downloads.

use http::HeaderMap;
use http::header::{CONTENT_TYPE, LOCATION};
use jiff::Timestamp;
use serde::Deserialize;
use url::Url;

use crate::_auth::{BotCredentials, TokenAudience};
use crate::_connector::{DownloadedMedia, bearer_headers};
use crate::_graph::{GRAPH_BASE_URL, GraphClient, GraphPage, RawGraphList};
use crate::_http::{
    HttpMethod, HttpRequest, ProtocolError, RequestKind, encode_segment, map_http_status,
    map_transport_error, validate_graph_next_link, validate_id, validate_tenant_storage_redirect,
};

/// OneDrive / SharePoint drive metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphDrive {
    pub id: String,
    pub web_url: Option<String>,
    pub drive_type: Option<String>,
    pub owner_user_id: Option<String>,
}

/// SharePoint / OneDrive item metadata returned by Graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphDriveItem {
    pub id: String,
    pub drive_id: Option<String>,
    pub site_id: Option<String>,
    pub name: Option<String>,
    pub size: Option<u64>,
    pub etag: Option<String>,
    pub ctag: Option<String>,
    pub web_url: Option<String>,
    pub mime_type: Option<String>,
    pub list_item_unique_id: Option<String>,
    pub parent_path: Option<String>,
}

/// Typed principal granted access on a Graph DriveItem permission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionPrincipal {
    User { id: String },
    Group { id: String },
    SiteUser { id: String },
    SiteGroup { id: u64, login_name: Option<String> },
    Unknown,
}

/// Sharing link facts on a Graph DriveItem permission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharingLink {
    pub scope: Option<String>,
    pub link_type: Option<String>,
    pub web_url: Option<String>,
}

/// Effective permission entry returned by `GET /drives/{drive}/items/{item}/permissions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrivePermission {
    pub id: String,
    pub roles: Vec<String>,
    pub expires_at: Option<Timestamp>,
    pub has_password: bool,
    pub principals: Vec<PermissionPrincipal>,
    pub link: Option<SharingLink>,
}

#[derive(Deserialize)]
struct RawDrive {
    id: Option<String>,
    #[serde(rename = "webUrl")]
    web_url: Option<String>,
    #[serde(rename = "driveType")]
    drive_type: Option<String>,
    owner: Option<RawOwner>,
}

#[derive(Deserialize)]
struct RawOwner {
    user: Option<RawIdentityRef>,
}

#[derive(Deserialize)]
struct RawIdentityRef {
    id: Option<String>,
    #[serde(rename = "loginName")]
    login_name: Option<String>,
}

#[derive(Deserialize)]
struct RawDriveItem {
    id: Option<String>,
    name: Option<String>,
    size: Option<u64>,
    #[serde(rename = "eTag")]
    etag: Option<String>,
    #[serde(rename = "cTag")]
    ctag: Option<String>,
    #[serde(rename = "webUrl")]
    web_url: Option<String>,
    file: Option<RawFileFacet>,
    #[serde(rename = "parentReference")]
    parent_reference: Option<RawParentReference>,
    #[serde(rename = "sharepointIds")]
    sharepoint_ids: Option<RawSharePointIds>,
}

#[derive(Deserialize)]
struct RawFileFacet {
    #[serde(rename = "mimeType")]
    mime_type: Option<String>,
}

#[derive(Deserialize)]
struct RawParentReference {
    #[serde(rename = "driveId")]
    drive_id: Option<String>,
    #[serde(rename = "siteId")]
    site_id: Option<String>,
    path: Option<String>,
}

#[derive(Deserialize)]
struct RawSharePointIds {
    #[serde(rename = "listItemUniqueId")]
    list_item_unique_id: Option<String>,
    #[serde(rename = "siteId")]
    site_id: Option<String>,
}

#[derive(Deserialize)]
struct RawPermission {
    id: Option<String>,
    #[serde(default)]
    roles: Vec<String>,
    #[serde(rename = "expirationDateTime")]
    expiration_date_time: Option<String>,
    #[serde(default, rename = "hasPassword")]
    has_password: bool,
    #[serde(rename = "grantedToV2")]
    granted_to_v2: Option<RawSharePointIdentitySet>,
    #[serde(default, rename = "grantedToIdentitiesV2")]
    granted_to_identities_v2: Vec<RawSharePointIdentitySet>,
    link: Option<RawSharingLink>,
}

#[derive(Deserialize)]
struct RawSharePointIdentitySet {
    user: Option<RawIdentityRef>,
    group: Option<RawIdentityRef>,
    #[serde(rename = "siteUser")]
    site_user: Option<RawIdentityRef>,
    #[serde(rename = "siteGroup")]
    site_group: Option<RawIdentityRef>,
}

#[derive(Deserialize)]
struct RawSharingLink {
    scope: Option<String>,
    #[serde(rename = "type")]
    link_type: Option<String>,
    #[serde(rename = "webUrl")]
    web_url: Option<String>,
}

impl GraphClient {
    /// Read a user's default OneDrive (`GET /v1.0/users/{user_id}/drive`).
    pub async fn get_user_drive(
        &self,
        creds: &BotCredentials,
        user_id: &str,
    ) -> Result<Option<GraphDrive>, ProtocolError> {
        let uid = encode_segment(validate_id(user_id, "user id")?)?;
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/users/{uid}/drive?$select=id,webUrl,driveType,owner"
        ))
        .map_err(|_| ProtocolError::InvalidInput("user drive URL"))?;
        let Some(raw) = self
            .get_json_optional::<RawDrive>(creds, RequestKind::GraphDrive, url)
            .await?
        else {
            return Ok(None);
        };
        let id = raw.id.ok_or(ProtocolError::Decode {
            operation: RequestKind::GraphDrive.as_str(),
        })?;
        Ok(Some(GraphDrive {
            id,
            web_url: raw.web_url,
            drive_type: raw.drive_type,
            owner_user_id: raw.owner.and_then(|o| o.user).and_then(|u| u.id),
        }))
    }

    /// Read a channel's SharePoint filesFolder driveItem
    /// (`GET /v1.0/teams/{team_id}/channels/{channel_id}/filesFolder`).
    pub async fn get_channel_files_folder(
        &self,
        creds: &BotCredentials,
        team_aad_group_id: &str,
        channel_id: &str,
    ) -> Result<GraphDriveItem, ProtocolError> {
        let team_seg = encode_segment(validate_id(team_aad_group_id, "team aadGroupId")?)?;
        let chan_seg = encode_segment(channel_id)?;
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/teams/{team_seg}/channels/{chan_seg}/filesFolder?$select=id,name,webUrl,parentReference,sharepointIds"
        ))
        .map_err(|_| ProtocolError::InvalidInput("channel filesFolder URL"))?;
        let raw: RawDriveItem = self
            .get_json(creds, RequestKind::GraphChannelFilesFolder, url)
            .await?;
        parse_drive_item(raw, RequestKind::GraphChannelFilesFolder)
    }

    /// Look up a DriveItem by exact drive ID and item ID (or SharePoint
    /// `listItemUniqueId`). Returns `Ok(None)` on HTTP 404.
    pub async fn get_drive_item_by_id(
        &self,
        creds: &BotCredentials,
        drive_id: &str,
        item_id: &str,
    ) -> Result<Option<GraphDriveItem>, ProtocolError> {
        let drive_seg = encode_segment(validate_id(drive_id, "drive id")?)?;
        let item_seg = encode_segment(validate_id(item_id, "item id")?)?;
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/drives/{drive_seg}/items/{item_seg}?$select=id,name,size,eTag,cTag,webUrl,file,parentReference,sharepointIds"
        ))
        .map_err(|_| ProtocolError::InvalidInput("drive item URL"))?;
        let Some(raw) = self
            .get_json_optional::<RawDriveItem>(creds, RequestKind::GraphDriveItem, url)
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(parse_drive_item(raw, RequestKind::GraphDriveItem)?))
    }

    /// Look up a DriveItem by validated drive-relative path segments
    /// (`GET /v1.0/drives/{drive_id}/root:/{segments}:`).
    pub async fn get_drive_item_by_relative_path(
        &self,
        creds: &BotCredentials,
        drive_id: &str,
        relative_segments: &[String],
    ) -> Result<Option<GraphDriveItem>, ProtocolError> {
        if relative_segments.is_empty() {
            return Err(ProtocolError::InvalidInput("empty relative drive path"));
        }
        let drive_seg = encode_segment(validate_id(drive_id, "drive id")?)?;
        let mut encoded = Vec::with_capacity(relative_segments.len());
        for seg in relative_segments {
            if seg.contains(['/', '\\', ':', '?', '#']) {
                return Err(ProtocolError::InvalidInput("invalid drive path segment"));
            }
            encoded.push(encode_segment(seg)?);
        }
        let path = encoded.join("/");
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/drives/{drive_seg}/root:/{path}:?$select=id,name,size,eTag,cTag,webUrl,file,parentReference,sharepointIds"
        ))
        .map_err(|_| ProtocolError::InvalidInput("drive relative path URL"))?;
        let Some(raw) = self
            .get_json_optional::<RawDriveItem>(creds, RequestKind::GraphDriveItem, url)
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(parse_drive_item(raw, RequestKind::GraphDriveItem)?))
    }

    /// List one page of effective permissions on a DriveItem.
    pub async fn list_drive_item_permissions_page(
        &self,
        creds: &BotCredentials,
        drive_id: &str,
        item_id: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<DrivePermission>, ProtocolError> {
        let drive_seg = encode_segment(validate_id(drive_id, "drive id")?)?;
        let item_seg = encode_segment(validate_id(item_id, "item id")?)?;
        let expected_prefix = format!("/v1.0/drives/{drive_seg}/items/{item_seg}/permissions");
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, &expected_prefix)?,
            None => Url::parse(&format!(
                "{GRAPH_BASE_URL}/drives/{drive_seg}/items/{item_seg}/permissions"
            ))
            .map_err(|_| ProtocolError::InvalidInput("drive permissions URL"))?,
        };
        let raw: RawGraphList<RawPermission> = self
            .get_json(creds, RequestKind::GraphDrivePermissions, url)
            .await?;
        let next = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, &expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw.value.into_iter().map(parse_permission).collect(),
            next_link: next,
        })
    }

    /// Download DriveItem content under `max_bytes`.
    /// Follows at most ONE Graph-issued HTTPS redirect to a host in
    /// `allowed_storage_hosts`, stripping `Authorization` and `Cookie` on the
    /// redirected fetch. Rejects chained redirects, non-HTTPS, IP literals,
    /// and unapproved hosts.
    pub async fn download_drive_item_content(
        &self,
        creds: &BotCredentials,
        drive_id: &str,
        item_id: &str,
        allowed_storage_hosts: &[String],
        max_bytes: usize,
    ) -> Result<DownloadedMedia, ProtocolError> {
        let drive_seg = encode_segment(validate_id(drive_id, "drive id")?)?;
        let item_seg = encode_segment(validate_id(item_id, "item id")?)?;
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/drives/{drive_seg}/items/{item_seg}/content"
        ))
        .map_err(|_| ProtocolError::InvalidInput("drive content URL"))?;
        let token = self.tokens.bot_token(creds, TokenAudience::Graph).await?;
        let first = self
            .transport
            .send(HttpRequest {
                kind: RequestKind::GraphDriveContent,
                method: HttpMethod::Get,
                url,
                headers: bearer_headers(&token)?,
                body: None,
                max_response_bytes: max_bytes,
            })
            .await
            .map_err(|e| map_transport_error(RequestKind::GraphDriveContent, e))?;

        if matches!(first.status, 301 | 302 | 303 | 307 | 308) {
            let location = first
                .headers
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(ProtocolError::RedirectRejected("missing Location header"))?;
            let target = validate_tenant_storage_redirect(location, allowed_storage_hosts)?;
            // Second request carries NO Authorization and NO Cookie headers.
            let second = self
                .transport
                .send(HttpRequest {
                    kind: RequestKind::TenantStorageDownload,
                    method: HttpMethod::Get,
                    url: target,
                    headers: HeaderMap::new(),
                    body: None,
                    max_response_bytes: max_bytes,
                })
                .await
                .map_err(|e| map_transport_error(RequestKind::TenantStorageDownload, e))?;
            if matches!(second.status, 300..=399) {
                return Err(ProtocolError::RedirectRejected(
                    "second redirect refused on storage download",
                ));
            }
            if second.status != 200 {
                return Err(map_http_status(
                    RequestKind::TenantStorageDownload,
                    second.status,
                    &second.headers,
                    (self.clock)(),
                ));
            }
            if second.body.len() > max_bytes {
                return Err(ProtocolError::TooLarge { max_bytes });
            }
            let content_type = second
                .headers
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            return Ok(DownloadedMedia {
                bytes: second.body,
                content_type,
            });
        }

        if first.status != 200 {
            return Err(map_http_status(
                RequestKind::GraphDriveContent,
                first.status,
                &first.headers,
                (self.clock)(),
            ));
        }
        if first.body.len() > max_bytes {
            return Err(ProtocolError::TooLarge { max_bytes });
        }
        let content_type = first
            .headers
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        Ok(DownloadedMedia {
            bytes: first.body,
            content_type,
        })
    }
}

fn parse_drive_item(raw: RawDriveItem, kind: RequestKind) -> Result<GraphDriveItem, ProtocolError> {
    let id = raw.id.ok_or(ProtocolError::Decode {
        operation: kind.as_str(),
    })?;
    let site_id = raw
        .parent_reference
        .as_ref()
        .and_then(|p| p.site_id.clone())
        .or_else(|| raw.sharepoint_ids.as_ref().and_then(|s| s.site_id.clone()));
    Ok(GraphDriveItem {
        id,
        drive_id: raw
            .parent_reference
            .as_ref()
            .and_then(|p| p.drive_id.clone()),
        site_id,
        name: raw.name,
        size: raw.size,
        etag: raw.etag,
        ctag: raw.ctag,
        web_url: raw.web_url,
        mime_type: raw.file.and_then(|f| f.mime_type),
        list_item_unique_id: raw.sharepoint_ids.and_then(|s| s.list_item_unique_id),
        parent_path: raw.parent_reference.and_then(|p| p.path),
    })
}

fn parse_permission(raw: RawPermission) -> DrivePermission {
    let mut principals = Vec::new();
    if let Some(set) = raw.granted_to_v2 {
        collect_principals(set, &mut principals);
    }
    for set in raw.granted_to_identities_v2 {
        collect_principals(set, &mut principals);
    }
    let expires_at = raw
        .expiration_date_time
        .as_deref()
        .and_then(|s| s.parse::<Timestamp>().ok());
    let link = raw.link.map(|l| SharingLink {
        scope: l.scope,
        link_type: l.link_type,
        web_url: l.web_url,
    });
    DrivePermission {
        id: raw.id.unwrap_or_default(),
        roles: raw.roles,
        expires_at,
        has_password: raw.has_password,
        principals,
        link,
    }
}

fn collect_principals(set: RawSharePointIdentitySet, out: &mut Vec<PermissionPrincipal>) {
    if let Some(u) = set.user
        && let Some(id) = u.id.filter(|s| !s.trim().is_empty())
    {
        out.push(PermissionPrincipal::User { id });
    }
    if let Some(g) = set.group
        && let Some(id) = g.id.filter(|s| !s.trim().is_empty())
    {
        out.push(PermissionPrincipal::Group { id });
    }
    if let Some(su) = set.site_user
        && let Some(id) = su.id.filter(|s| !s.trim().is_empty())
    {
        out.push(PermissionPrincipal::SiteUser { id });
    }
    if let Some(sg) = set.site_group
        && let Some(id) = sg.id.as_deref().and_then(|s| s.trim().parse::<u64>().ok())
    {
        out.push(PermissionPrincipal::SiteGroup {
            id,
            login_name: sg.login_name,
        });
    }
}
