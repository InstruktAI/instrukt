//! Complete conversation audience enumeration and effective read-grant proof
//! for shared Teams files (`groupChat` and `channel`, `@architecture#File authority`).
//!
//! Security invariants:
//! - Never infers access from folder location, app permission, or partial roster.
//! - Requires every member of the current complete chat or channel roster
//!   (including sender and indirect participants) to resolve to a valid Entra
//!   user GUID and to be covered by the union of effective, unexpired,
//!   non-password read grants on the pinned item.
//! - Numeric SharePoint `siteGroup` principals are resolved ONLY on the pinned
//!   selected site via the dedicated `SharePointClient`, expanding Microsoft 365
//!   connected-group claims (`<guid>` via current Graph group members; `<guid>_o`
//!   via current Graph group owners ONLY). Hidden/unresolved members provide no
//!   inferred coverage.

use std::collections::HashSet;

use instrukt_connector::AttachmentFetchError;
use teams_protocol::{
    BotCredentials, Clock, ConnectedGroupClaim, DrivePermission, GraphClient, GraphDriveItem,
    GraphRosterMember, MAX_CONTINUATION_PAGES, PermissionPrincipal, ProtocolError,
    SharePointClient, is_approved_sharepoint_host, is_guid, parse_connected_group_claim,
};
use url::Url;

use crate::_intake::TeamsConversationKind;
use crate::_outside::{OutsideTransport, connector_error};
use crate::_standing::SiteReaderConfig;

/// Maximum number of nested Entra groups expanded while proving one file's
/// effective audience coverage.
const MAX_EXPANDED_GROUPS: usize = 32;

/// Pinned SharePoint selected-site target verified against configured
/// `sharepoint_origin` and `allowed_site_ids`.
pub(crate) struct PinnedChannelSite<'a> {
    pub site_url: String,
    pub reader: &'a SiteReaderConfig,
}

/// Inputs for proving complete shared-conversation audience coverage on a
/// pinned DriveItem before downloading its bytes.
pub(crate) struct AudienceCheckInputs<'a> {
    pub creds: &'a BotCredentials,
    pub tenant_id: &'a str,
    pub sender_aad_id: &'a str,
    pub kind: TeamsConversationKind,
    pub conversation_id: &'a str,
    pub channel_id: Option<&'a str>,
    pub team_aad_group_id: Option<&'a str>,
    pub drive_id: &'a str,
    pub drive_owner_user_id: Option<&'a str>,
    pub item: &'a GraphDriveItem,
    pub pinned_site: Option<PinnedChannelSite<'a>>,
    pub graph: &'a GraphClient,
    pub sharepoint: &'a SharePointClient,
    pub transport: &'a OutsideTransport,
    pub clock: &'a Clock,
}

/// Prove that every current member of the shared conversation (including the
/// sender and any indirect participants) has an effective, unexpired read grant
/// on `inputs.item`. Returns `Err(AttachmentFetchError::NotPermitted)` on any
/// missing coverage or incomplete/unresolvable audience, and
/// `Err(AttachmentFetchError::Unavailable(_))` only on transient outages.
pub(crate) async fn prove_shared_audience(
    inputs: &AudienceCheckInputs<'_>,
) -> Result<(), AttachmentFetchError> {
    let roster = fetch_complete_audience(inputs).await?;
    let mut audience = HashSet::with_capacity(roster.len());
    let mut all_same_tenant = true;

    for member in &roster {
        let Some(uid) = member.user_id.as_deref() else {
            return Err(AttachmentFetchError::NotPermitted);
        };
        if !is_guid(uid) {
            return Err(AttachmentFetchError::NotPermitted);
        }
        if !member
            .tenant_id
            .as_deref()
            .is_some_and(|tid| tid.eq_ignore_ascii_case(inputs.tenant_id))
        {
            all_same_tenant = false;
        }
        audience.insert(uid.to_ascii_lowercase());
    }

    if audience.is_empty() || !audience.contains(&inputs.sender_aad_id.to_ascii_lowercase()) {
        return Err(AttachmentFetchError::NotPermitted);
    }

    let permissions = fetch_complete_permissions(inputs).await?;
    let now = (inputs.clock)();
    let mut covered = HashSet::new();

    if let Some(owner) = inputs.drive_owner_user_id
        && is_guid(owner)
    {
        covered.insert(owner.to_ascii_lowercase());
    }

    let mut expanded_members = HashSet::new();
    let mut expanded_owners = HashSet::new();

    for perm in &permissions {
        if perm.has_password {
            continue;
        }
        if perm.expires_at.is_some_and(|exp| exp <= now) {
            continue;
        }
        if !has_read_role(&perm.roles) {
            continue;
        }

        if let Some(link) = &perm.link
            && link
                .scope
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("organization"))
            && all_same_tenant
            && sharing_link_matches_item(link.web_url.as_deref(), inputs.item.web_url.as_deref())
        {
            covered.extend(audience.iter().cloned());
        }

        for principal in &perm.principals {
            match principal {
                PermissionPrincipal::User { id } | PermissionPrincipal::SiteUser { id } => {
                    if is_guid(id) {
                        covered.insert(id.to_ascii_lowercase());
                    }
                }
                PermissionPrincipal::Group { id } => {
                    if is_guid(id) {
                        expand_group_members(inputs, id, &mut covered, &mut expanded_members)
                            .await?;
                    }
                }
                PermissionPrincipal::SiteGroup { id, .. } => {
                    if inputs.kind == TeamsConversationKind::Channel
                        && let Some(pinned) = &inputs.pinned_site
                    {
                        resolve_site_group(
                            inputs,
                            pinned,
                            *id,
                            &mut covered,
                            &mut expanded_members,
                            &mut expanded_owners,
                        )
                        .await?;
                    }
                }
                PermissionPrincipal::Unknown => {}
            }
        }
    }

    if audience.iter().all(|uid| covered.contains(uid)) {
        Ok(())
    } else {
        Err(AttachmentFetchError::NotPermitted)
    }
}

async fn fetch_complete_audience(
    inputs: &AudienceCheckInputs<'_>,
) -> Result<Vec<GraphRosterMember>, AttachmentFetchError> {
    let mut members = Vec::new();
    let mut next_link: Option<String> = None;
    let mut seen_links = HashSet::new();
    let mut pages = 0usize;

    loop {
        if pages >= MAX_CONTINUATION_PAGES {
            return Err(AttachmentFetchError::NotPermitted);
        }
        pages += 1;

        let page = match inputs.kind {
            TeamsConversationKind::GroupChat => inputs
                .graph
                .list_chat_members_page(inputs.creds, inputs.conversation_id, next_link.as_deref())
                .await
                .map_err(|err| map_fetch_error(err, inputs.transport))?,
            TeamsConversationKind::Channel => {
                let team_guid = inputs
                    .team_aad_group_id
                    .ok_or(AttachmentFetchError::NotPermitted)?;
                let channel_id = inputs
                    .channel_id
                    .ok_or(AttachmentFetchError::NotPermitted)?;
                inputs
                    .graph
                    .list_channel_members_page(
                        inputs.creds,
                        team_guid,
                        channel_id,
                        next_link.as_deref(),
                    )
                    .await
                    .map_err(|err| map_fetch_error(err, inputs.transport))?
            }
            TeamsConversationKind::Personal => return Err(AttachmentFetchError::NotPermitted),
        };

        members.extend(page.items);
        match page.next_link {
            None => return Ok(members),
            Some(link) => {
                if !seen_links.insert(link.clone()) {
                    return Err(AttachmentFetchError::NotPermitted);
                }
                next_link = Some(link);
            }
        }
    }
}

async fn fetch_complete_permissions(
    inputs: &AudienceCheckInputs<'_>,
) -> Result<Vec<DrivePermission>, AttachmentFetchError> {
    let mut permissions = Vec::new();
    let mut next_link: Option<String> = None;
    let mut seen_links = HashSet::new();
    let mut pages = 0usize;

    loop {
        if pages >= MAX_CONTINUATION_PAGES {
            return Err(AttachmentFetchError::NotPermitted);
        }
        pages += 1;

        let page = inputs
            .graph
            .list_drive_item_permissions_page(
                inputs.creds,
                inputs.drive_id,
                &inputs.item.id,
                next_link.as_deref(),
            )
            .await
            .map_err(|err| map_fetch_error(err, inputs.transport))?;

        permissions.extend(page.items);
        match page.next_link {
            None => return Ok(permissions),
            Some(link) => {
                if !seen_links.insert(link.clone()) {
                    return Err(AttachmentFetchError::NotPermitted);
                }
                next_link = Some(link);
            }
        }
    }
}

async fn expand_group_members(
    inputs: &AudienceCheckInputs<'_>,
    root_group_id: &str,
    covered: &mut HashSet<String>,
    expanded: &mut HashSet<String>,
) -> Result<(), AttachmentFetchError> {
    let mut queue = vec![root_group_id.to_ascii_lowercase()];

    while let Some(group_id) = queue.pop() {
        if !expanded.insert(group_id.clone()) {
            continue;
        }
        if expanded.len() > MAX_EXPANDED_GROUPS {
            return Err(AttachmentFetchError::NotPermitted);
        }

        let mut next_link: Option<String> = None;
        let mut seen_links = HashSet::new();
        let mut pages = 0usize;

        loop {
            if pages >= MAX_CONTINUATION_PAGES {
                return Err(AttachmentFetchError::NotPermitted);
            }
            pages += 1;

            let page = inputs
                .graph
                .list_group_members_page(inputs.creds, &group_id, next_link.as_deref())
                .await
                .map_err(|err| map_fetch_error(err, inputs.transport))?;

            for member in page.items {
                if !is_guid(&member.id) {
                    continue;
                }
                match member.odata_type.as_deref() {
                    Some(t) if t.eq_ignore_ascii_case("#microsoft.graph.group") => {
                        queue.push(member.id.to_ascii_lowercase());
                    }
                    Some(t) if t.eq_ignore_ascii_case("#microsoft.graph.user") => {
                        covered.insert(member.id.to_ascii_lowercase());
                    }
                    None => {
                        covered.insert(member.id.to_ascii_lowercase());
                    }
                    Some(_) => {}
                }
            }

            match page.next_link {
                None => break,
                Some(link) => {
                    if !seen_links.insert(link.clone()) {
                        return Err(AttachmentFetchError::NotPermitted);
                    }
                    next_link = Some(link);
                }
            }
        }
    }

    Ok(())
}

async fn expand_group_owners(
    inputs: &AudienceCheckInputs<'_>,
    group_id: &str,
    covered: &mut HashSet<String>,
    expanded_owners: &mut HashSet<String>,
) -> Result<(), AttachmentFetchError> {
    let key = group_id.to_ascii_lowercase();
    if !expanded_owners.insert(key.clone()) {
        return Ok(());
    }
    if expanded_owners.len() > MAX_EXPANDED_GROUPS {
        return Err(AttachmentFetchError::NotPermitted);
    }

    let mut next_link: Option<String> = None;
    let mut seen_links = HashSet::new();
    let mut pages = 0usize;

    loop {
        if pages >= MAX_CONTINUATION_PAGES {
            return Err(AttachmentFetchError::NotPermitted);
        }
        pages += 1;

        let page = inputs
            .graph
            .list_group_owners_page(inputs.creds, &key, next_link.as_deref())
            .await
            .map_err(|err| map_fetch_error(err, inputs.transport))?;

        for owner in page.items {
            if !is_guid(&owner.id) {
                continue;
            }
            if owner
                .odata_type
                .as_deref()
                .is_none_or(|t| t.eq_ignore_ascii_case("#microsoft.graph.user"))
            {
                covered.insert(owner.id.to_ascii_lowercase());
            }
        }

        match page.next_link {
            None => return Ok(()),
            Some(link) => {
                if !seen_links.insert(link.clone()) {
                    return Err(AttachmentFetchError::NotPermitted);
                }
                next_link = Some(link);
            }
        }
    }
}

async fn resolve_site_group(
    inputs: &AudienceCheckInputs<'_>,
    pinned: &PinnedChannelSite<'_>,
    site_group_id: u64,
    covered: &mut HashSet<String>,
    expanded_members: &mut HashSet<String>,
    expanded_owners: &mut HashSet<String>,
) -> Result<(), AttachmentFetchError> {
    let mut next_link: Option<String> = None;
    let mut seen_links = HashSet::new();
    let mut pages = 0usize;

    loop {
        if pages >= MAX_CONTINUATION_PAGES {
            return Err(AttachmentFetchError::NotPermitted);
        }
        pages += 1;

        let page = inputs
            .sharepoint
            .list_site_group_users_page(
                &pinned.reader.credentials,
                &pinned.reader.sharepoint_host,
                &pinned.site_url,
                site_group_id,
                next_link.as_deref(),
            )
            .await
            .map_err(|err| map_fetch_error(err, inputs.transport))?;

        for user in page.items {
            if user.is_hidden_in_ui {
                continue;
            }
            match parse_connected_group_claim(&user.login_name) {
                Some(ConnectedGroupClaim::Members { aad_group_id }) => {
                    expand_group_members(inputs, &aad_group_id, covered, expanded_members).await?;
                }
                Some(ConnectedGroupClaim::Owners { aad_group_id }) => {
                    expand_group_owners(inputs, &aad_group_id, covered, expanded_owners).await?;
                }
                None => {
                    if let Some(oid) = user.aad_object_id.as_deref()
                        && is_guid(oid)
                    {
                        covered.insert(oid.to_ascii_lowercase());
                    }
                }
            }
        }

        match page.next_link {
            None => return Ok(()),
            Some(link) => {
                if !seen_links.insert(link.clone()) {
                    return Err(AttachmentFetchError::NotPermitted);
                }
                next_link = Some(link);
            }
        }
    }
}

fn has_read_role(roles: &[String]) -> bool {
    roles.iter().any(|r| {
        let trimmed = r.trim();
        trimmed.eq_ignore_ascii_case("read")
            || trimmed.eq_ignore_ascii_case("write")
            || trimmed.eq_ignore_ascii_case("owner")
    })
}

fn sharing_link_matches_item(link_url: Option<&str>, item_url: Option<&str>) -> bool {
    let Some(link_raw) = link_url else {
        return true;
    };
    let Ok(link) = Url::parse(link_raw) else {
        return false;
    };
    if link.scheme() != "https" || !link.username().is_empty() || link.password().is_some() {
        return false;
    }
    let Some(link_host) = link.host_str() else {
        return false;
    };
    if !is_approved_sharepoint_host(link_host) {
        return false;
    }
    if let Some(item_raw) = item_url {
        let Ok(item) = Url::parse(item_raw) else {
            return false;
        };
        let Some(item_host) = item.host_str() else {
            return false;
        };
        if !link_host.eq_ignore_ascii_case(item_host) {
            return false;
        }
    }
    true
}

pub(crate) fn map_fetch_error(
    err: ProtocolError,
    transport: &OutsideTransport,
) -> AttachmentFetchError {
    match err {
        ProtocolError::TooLarge { .. } => AttachmentFetchError::TooLarge,
        ProtocolError::RateLimited { .. } | ProtocolError::Transient { .. } => {
            AttachmentFetchError::Unavailable(connector_error(err, transport))
        }
        ProtocolError::AuthFailed(_)
        | ProtocolError::Forbidden { .. }
        | ProtocolError::NotFound { .. }
        | ProtocolError::UntrustedOrigin(_)
        | ProtocolError::RedirectRejected(_)
        | ProtocolError::InvalidInput(_)
        | ProtocolError::InvalidConfig(_)
        | ProtocolError::BudgetExceeded(_)
        | ProtocolError::Decode { .. }
        | ProtocolError::UncertainWrite { .. } => AttachmentFetchError::NotPermitted,
    }
}
