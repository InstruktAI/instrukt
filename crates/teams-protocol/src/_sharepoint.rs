//! SharePoint Online selected-site REST client for resolving numeric
//! `siteGroup` principals to directory claims and users (ADR 0011).

use std::sync::Arc;

use http::header::ACCEPT;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::_auth::{SiteReaderCredentials, TokenProvider};
use crate::_connector::bearer_headers;
use crate::_http::{
    Clock, HttpMethod, HttpRequest, HttpTransport, MAX_JSON_RESPONSE_BYTES, ProtocolError,
    RequestKind, is_guid, map_http_status, map_transport_error, validate_sharepoint_next_link,
    validate_sharepoint_site_url,
};

/// One page of SharePoint site-group user entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharePointPage<T> {
    pub items: Vec<T>,
    pub next_link: Option<String>,
}

/// SharePoint site-group member entry returned by
/// `GET {site_url}/_api/web/sitegroups({id})/users`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteGroupUser {
    pub id: Option<u64>,
    pub login_name: String,
    pub principal_type: Option<u32>,
    pub aad_object_id: Option<String>,
    pub email: Option<String>,
    pub is_hidden_in_ui: bool,
}

/// Microsoft 365 connected-group claim parsed from a SharePoint site-group
/// member `LoginName` (`c:0o.c|federateddirectoryclaimprovider|<guid>[_o]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectedGroupClaim {
    /// Full Microsoft 365 group members claim (`<guid>`).
    Members { aad_group_id: String },
    /// Microsoft 365 group owners-only claim (`<guid>_o`).
    Owners { aad_group_id: String },
}

/// Parse a SharePoint federated directory claim into a connected Microsoft 365
/// group claim. Never treats group titles or arbitrary strings as group claims.
pub fn parse_connected_group_claim(login_name: &str) -> Option<ConnectedGroupClaim> {
    const PREFIX: &str = "c:0o.c|federateddirectoryclaimprovider|";
    let lower = login_name.trim().to_ascii_lowercase();
    let suffix = lower.strip_prefix(PREFIX)?;
    if let Some(guid) = suffix.strip_suffix("_o") {
        is_guid(guid).then(|| ConnectedGroupClaim::Owners {
            aad_group_id: guid.to_owned(),
        })
    } else {
        is_guid(suffix).then(|| ConnectedGroupClaim::Members {
            aad_group_id: suffix.to_owned(),
        })
    }
}

/// Selected-site SharePoint REST client authenticated with dedicated PS256
/// certificate assertions.
pub struct SharePointClient {
    transport: Arc<dyn HttpTransport>,
    tokens: Arc<TokenProvider>,
    clock: Clock,
}

impl SharePointClient {
    pub fn new(
        transport: Arc<dyn HttpTransport>,
        tokens: Arc<TokenProvider>,
        clock: Clock,
    ) -> Self {
        Self {
            transport,
            tokens,
            clock,
        }
    }

    /// Fetch one page of users/claims in numeric SharePoint group `site_group_id`
    /// on `site_url`, validating `site_url` and any continuation link against
    /// `pinned_origin_host`.
    pub async fn list_site_group_users_page(
        &self,
        creds: &SiteReaderCredentials,
        pinned_origin_host: &str,
        site_url: &str,
        site_group_id: u64,
        next_link: Option<&str>,
    ) -> Result<SharePointPage<SiteGroupUser>, ProtocolError> {
        let pinned_site = validate_sharepoint_site_url(site_url, pinned_origin_host)?;
        let host = pinned_site
            .host_str()
            .ok_or(ProtocolError::UntrustedOrigin("missing SharePoint host"))?
            .to_ascii_lowercase();
        let url = match next_link {
            Some(link) => validate_sharepoint_next_link(link, &pinned_site)?,
            None => Url::parse(&format!(
                "{}/_api/web/sitegroups({site_group_id})/users",
                pinned_site.as_str().trim_end_matches('/')
            ))
            .map_err(|_| ProtocolError::InvalidInput("SharePoint sitegroups URL"))?,
        };
        let token = self.tokens.sharepoint_token(creds, &host).await?;
        let mut headers = bearer_headers(&token)?;
        headers.insert(
            ACCEPT,
            http::HeaderValue::from_static("application/json;odata=nometadata"),
        );
        let resp = self
            .transport
            .send(HttpRequest {
                kind: RequestKind::SharePointSiteGroupUsers,
                method: HttpMethod::Get,
                url,
                headers,
                body: None,
                max_response_bytes: MAX_JSON_RESPONSE_BYTES,
            })
            .await
            .map_err(|e| map_transport_error(RequestKind::SharePointSiteGroupUsers, e))?;
        if resp.status != 200 {
            return Err(map_http_status(
                RequestKind::SharePointSiteGroupUsers,
                resp.status,
                &resp.headers,
                (self.clock)(),
            ));
        }
        parse_site_group_users_page(&resp.body, &pinned_site)
    }
}

#[derive(Deserialize)]
struct RawSiteUser {
    #[serde(rename = "Id")]
    id: Option<u64>,
    #[serde(rename = "LoginName")]
    login_name: Option<String>,
    #[serde(rename = "PrincipalType")]
    principal_type: Option<u32>,
    #[serde(rename = "Email")]
    email: Option<String>,
    #[serde(default, rename = "IsHiddenInUI")]
    is_hidden_in_ui: bool,
    #[serde(rename = "AadObjectId")]
    aad_object_id: Option<RawAadObjectId>,
}

#[derive(Deserialize)]
struct RawAadObjectId {
    #[serde(rename = "NameId")]
    name_id: Option<String>,
}

fn parse_site_group_users_page(
    body: &[u8],
    pinned_site: &Url,
) -> Result<SharePointPage<SiteGroupUser>, ProtocolError> {
    let val: Value = serde_json::from_slice(body).map_err(|_| ProtocolError::Decode {
        operation: RequestKind::SharePointSiteGroupUsers.as_str(),
    })?;
    let (raw_items, raw_next) = if let Some(arr) = val.get("value").and_then(Value::as_array) {
        let next = val
            .get("odata.nextLink")
            .or_else(|| val.get("@odata.nextLink"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        (arr.clone(), next)
    } else if let Some(d) = val.get("d")
        && let Some(arr) = d.get("results").and_then(Value::as_array)
    {
        let next = d.get("__next").and_then(Value::as_str).map(str::to_owned);
        (arr.clone(), next)
    } else {
        return Err(ProtocolError::Decode {
            operation: RequestKind::SharePointSiteGroupUsers.as_str(),
        });
    };

    let next_link = raw_next
        .map(|link| validate_sharepoint_next_link(&link, pinned_site).map(|u| u.into()))
        .transpose()?;

    let mut items = Vec::with_capacity(raw_items.len());
    for entry in raw_items {
        let parsed: RawSiteUser =
            serde_json::from_value(entry).map_err(|_| ProtocolError::Decode {
                operation: RequestKind::SharePointSiteGroupUsers.as_str(),
            })?;
        let Some(login_name) = parsed.login_name.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        items.push(SiteGroupUser {
            id: parsed.id,
            login_name,
            principal_type: parsed.principal_type,
            aad_object_id: parsed.aad_object_id.and_then(|a| a.name_id),
            email: parsed.email,
            is_hidden_in_ui: parsed.is_hidden_in_ui,
        });
    }
    Ok(SharePointPage { items, next_link })
}
