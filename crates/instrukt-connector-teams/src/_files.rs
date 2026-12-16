//! Authenticated, audience-verified Teams attachment retrieval (`T8`,
//! `@architecture#File authority`).
//!
//! Covers:
//! - Verified Bot Connector media attachments (`teams-media:<id>`).
//! - Verified channel message-bound hosted content (`teams-hosted:...`).
//! - Personal typed shares resolved in the sender's OneDrive by immutable
//!   identity, with credential-free drive-relative path fallback strictly on
//!   HTTP 404 ID miss and never on access denial.
//! - Shared group chat and channel references resolved read-only against
//!   pinned sender OneDrive or channel `filesFolder`, requiring complete
//!   current audience coverage before any content download and repeating
//!   association, version (`eTag`/`cTag`), and audience proof immediately
//!   before streaming bytes under `max_bytes`.

use instrukt_connector::{Attachment, AttachmentFetchError, FetchedAttachment, RequestContext};
use teams_protocol::{
    BotCredentials, ChannelHostedContentTarget, Clock, ConnectorClient, GraphClient, GraphDrive,
    GraphDriveItem, ProtocolError, SharePointClient, is_approved_sharepoint_host, is_guid,
    validate_sharepoint_site_url,
};
use url::Url;

use crate::_audience::{
    AudienceCheckInputs, PinnedChannelSite, map_fetch_error, prove_shared_audience,
};
use crate::_intake::{TeamsConversationKind, TeamsDestination, parse_verified_destination};
use crate::_outside::OutsideTransport;
use crate::_standing::SiteReaderConfig;

const MEDIA_LOCATOR_PREFIX: &str = "teams-media:";
const HOSTED_LOCATOR_PREFIX: &str = "teams-hosted:";

/// Inputs for fetching one attachment from an admitted Teams turn.
pub(crate) struct FileFetchInputs<'a> {
    pub registration: &'a str,
    pub tenant_id: &'a str,
    pub bot_app_id: &'a str,
    pub creds: &'a BotCredentials,
    pub site_reader: Option<&'a SiteReaderConfig>,
    pub graph: &'a GraphClient,
    pub connector: &'a ConnectorClient,
    pub sharepoint: &'a SharePointClient,
    pub transport: &'a OutsideTransport,
    pub clock: &'a Clock,
}

/// Resolved read-only drive item along with its pinned container metadata.
struct PinnedDriveItem {
    drive_id: String,
    drive_web_url: Option<String>,
    drive_owner_user_id: Option<String>,
    item: GraphDriveItem,
    pinned_site_url: Option<String>,
}

/// Fetch one attachment for an admitted Teams message, enforcing registration,
/// tenant, bot, message, identity, audience, version, redirect, and byte-cap
/// invariants before returning bytes.
pub(crate) async fn fetch_teams_attachment(
    inputs: &FileFetchInputs<'_>,
    conversation: &str,
    message: &str,
    attachment: &Attachment,
    max_bytes: usize,
    context: RequestContext<'_>,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    let (_envelope, dest, service_url) = parse_verified_destination(
        inputs.registration,
        inputs.tenant_id,
        inputs.bot_app_id,
        conversation,
        context,
    )
    .map_err(|_| AttachmentFetchError::NotPermitted)?;

    // Bind attachment retrieval to the exact verified addressed message.
    if dest.reply_to_activity_id != message {
        return Err(AttachmentFetchError::NotPermitted);
    }

    if let Some(locator) = attachment.locator.as_deref() {
        if let Some(media_id) = locator.strip_prefix(MEDIA_LOCATOR_PREFIX) {
            return fetch_connector_media(inputs, &service_url, attachment, media_id, max_bytes)
                .await;
        }
        if let Some(hosted_spec) = locator.strip_prefix(HOSTED_LOCATOR_PREFIX) {
            return fetch_channel_hosted_content(
                inputs,
                &dest,
                &service_url,
                message,
                attachment,
                hosted_spec,
                max_bytes,
            )
            .await;
        }
    }

    match dest.kind {
        TeamsConversationKind::Personal => {
            fetch_personal_file(inputs, &dest, attachment, max_bytes).await
        }
        TeamsConversationKind::GroupChat => {
            fetch_shared_group_file(inputs, &dest, attachment, max_bytes).await
        }
        TeamsConversationKind::Channel => {
            fetch_shared_channel_file(inputs, &dest, &service_url, attachment, max_bytes).await
        }
    }
}

async fn fetch_connector_media(
    inputs: &FileFetchInputs<'_>,
    service_url: &Url,
    attachment: &Attachment,
    media_id: &str,
    max_bytes: usize,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    if media_id.is_empty() || media_id != attachment.id {
        return Err(AttachmentFetchError::NotPermitted);
    }
    let media = inputs
        .connector
        .download_attachment_view(inputs.creds, service_url, media_id, "original", max_bytes)
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?;

    let normalized =
        normalize_media_type(media.content_type.as_deref(), None, &attachment.media_type);
    Ok(FetchedAttachment {
        bytes: media.bytes,
        media_type: normalized,
        name: Some(attachment.name.clone()),
    })
}

async fn fetch_channel_hosted_content(
    inputs: &FileFetchInputs<'_>,
    dest: &TeamsDestination,
    service_url: &Url,
    message: &str,
    attachment: &Attachment,
    hosted_spec: &str,
    max_bytes: usize,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    if dest.kind != TeamsConversationKind::Channel {
        return Err(AttachmentFetchError::NotPermitted);
    }
    let parts: Vec<&str> = hosted_spec.split('|').collect();
    if parts.len() != 5 {
        return Err(AttachmentFetchError::NotPermitted);
    }
    let (spec_team, spec_chan, spec_root, spec_reply, spec_hosted_id) =
        (parts[0], parts[1], parts[2], parts[3], parts[4]);

    if spec_hosted_id.is_empty() || spec_hosted_id != attachment.id {
        return Err(AttachmentFetchError::NotPermitted);
    }
    if dest.channel_id.as_deref() != Some(spec_chan)
        || dest.thread_root_id.as_deref() != Some(spec_root)
    {
        return Err(AttachmentFetchError::NotPermitted);
    }
    let reply_id = if spec_reply.is_empty() {
        if message != spec_root {
            return Err(AttachmentFetchError::NotPermitted);
        }
        None
    } else {
        if message != spec_reply {
            return Err(AttachmentFetchError::NotPermitted);
        }
        Some(spec_reply)
    };

    let team_guid = resolve_team_guid(inputs, dest, service_url).await?;
    if !team_guid.eq_ignore_ascii_case(spec_team) {
        return Err(AttachmentFetchError::NotPermitted);
    }

    let media = inputs
        .graph
        .get_channel_hosted_content(
            inputs.creds,
            ChannelHostedContentTarget {
                team_aad_group_id: &team_guid,
                channel_id: spec_chan,
                root_message_id: spec_root,
                reply_id,
                hosted_content_id: spec_hosted_id,
            },
            max_bytes,
        )
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?;

    let normalized =
        normalize_media_type(media.content_type.as_deref(), None, &attachment.media_type);
    Ok(FetchedAttachment {
        bytes: media.bytes,
        media_type: normalized,
        name: Some(attachment.name.clone()),
    })
}

async fn fetch_personal_file(
    inputs: &FileFetchInputs<'_>,
    dest: &TeamsDestination,
    attachment: &Attachment,
    max_bytes: usize,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    let drive = resolve_sender_drive(inputs, &dest.sender_aad_id).await?;
    let pinned = resolve_in_drive(
        inputs,
        &drive.id,
        drive.web_url.as_deref(),
        drive.owner_user_id.as_deref(),
        attachment,
        false,
    )
    .await?
    .ok_or(AttachmentFetchError::NotPermitted)?;

    if pinned.item.size.is_some_and(|s| s > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }

    // Immediately before content: re-fetch the pinned item by immutable drive
    // and item ID, rejecting any replacement or version drift.
    let rechecked = recheck_pinned_item(inputs, &pinned, attachment.locator.as_deref()).await?;
    if rechecked.size.is_some_and(|s| s > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }

    download_pinned_content(inputs, &pinned, &rechecked, attachment, max_bytes).await
}

async fn fetch_shared_group_file(
    inputs: &FileFetchInputs<'_>,
    dest: &TeamsDestination,
    attachment: &Attachment,
    max_bytes: usize,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    let drive = resolve_sender_drive(inputs, &dest.sender_aad_id).await?;
    let pinned = resolve_in_drive(
        inputs,
        &drive.id,
        drive.web_url.as_deref(),
        drive.owner_user_id.as_deref(),
        attachment,
        true,
    )
    .await?
    .ok_or(AttachmentFetchError::NotPermitted)?;

    if pinned.item.size.is_some_and(|s| s > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }

    let audience_inputs = AudienceCheckInputs {
        creds: inputs.creds,
        tenant_id: &dest.tenant_id,
        sender_aad_id: &dest.sender_aad_id,
        kind: TeamsConversationKind::GroupChat,
        conversation_id: &dest.conversation_id,
        channel_id: None,
        team_aad_group_id: None,
        drive_id: &pinned.drive_id,
        drive_owner_user_id: pinned.drive_owner_user_id.as_deref(),
        item: &pinned.item,
        pinned_site: None,
        graph: inputs.graph,
        sharepoint: inputs.sharepoint,
        transport: inputs.transport,
        clock: inputs.clock,
    };
    prove_shared_audience(&audience_inputs).await?;

    // Immediately before content: repeat association, version, and audience
    // checks so post-capture replacements or revoked grants fail closed.
    let rechecked = recheck_pinned_item(inputs, &pinned, attachment.locator.as_deref()).await?;
    if rechecked.size.is_some_and(|s| s > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }
    let recheck_audience = AudienceCheckInputs {
        item: &rechecked,
        ..audience_inputs
    };
    prove_shared_audience(&recheck_audience).await?;

    download_pinned_content(inputs, &pinned, &rechecked, attachment, max_bytes).await
}

async fn fetch_shared_channel_file(
    inputs: &FileFetchInputs<'_>,
    dest: &TeamsDestination,
    service_url: &Url,
    attachment: &Attachment,
    max_bytes: usize,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    let channel_id = dest
        .channel_id
        .as_deref()
        .ok_or(AttachmentFetchError::NotPermitted)?;
    let team_guid = resolve_team_guid(inputs, dest, service_url).await?;

    // Prefer the channel's SharePoint filesFolder drive; fall back to sender's
    // OneDrive only if the attachment is not in the channel filesFolder.
    let folder = inputs
        .graph
        .get_channel_files_folder(inputs.creds, &team_guid, channel_id)
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?;

    let mut pinned = resolve_in_channel_files_folder(inputs, &folder, attachment).await?;
    if pinned.is_none()
        && let Ok(drive) = resolve_sender_drive(inputs, &dest.sender_aad_id).await
    {
        pinned = resolve_in_drive(
            inputs,
            &drive.id,
            drive.web_url.as_deref(),
            drive.owner_user_id.as_deref(),
            attachment,
            true,
        )
        .await?;
    }

    let pinned = pinned.ok_or(AttachmentFetchError::NotPermitted)?;
    if pinned.item.size.is_some_and(|s| s > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }

    let pinned_site = build_pinned_site(inputs.site_reader, &pinned);
    let audience_inputs = AudienceCheckInputs {
        creds: inputs.creds,
        tenant_id: &dest.tenant_id,
        sender_aad_id: &dest.sender_aad_id,
        kind: TeamsConversationKind::Channel,
        conversation_id: &dest.conversation_id,
        channel_id: Some(channel_id),
        team_aad_group_id: Some(&team_guid),
        drive_id: &pinned.drive_id,
        drive_owner_user_id: pinned.drive_owner_user_id.as_deref(),
        item: &pinned.item,
        pinned_site,
        graph: inputs.graph,
        sharepoint: inputs.sharepoint,
        transport: inputs.transport,
        clock: inputs.clock,
    };
    prove_shared_audience(&audience_inputs).await?;

    // Immediately before content: repeat association, version, and audience
    // checks so post-capture replacements or broken-inheritance revocations
    // fail closed without reading bytes.
    let rechecked = recheck_pinned_item(inputs, &pinned, attachment.locator.as_deref()).await?;
    if rechecked.size.is_some_and(|s| s > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }
    let recheck_pinned_site = build_pinned_site(inputs.site_reader, &pinned);
    let recheck_audience = AudienceCheckInputs {
        item: &rechecked,
        pinned_site: recheck_pinned_site,
        ..audience_inputs
    };
    prove_shared_audience(&recheck_audience).await?;

    download_pinned_content(inputs, &pinned, &rechecked, attachment, max_bytes).await
}

fn build_pinned_site<'a>(
    site_reader: Option<&'a SiteReaderConfig>,
    pinned: &PinnedDriveItem,
) -> Option<PinnedChannelSite<'a>> {
    let reader = site_reader?;
    let site_url = pinned.pinned_site_url.as_ref()?;
    let item_site_id = pinned.item.site_id.as_deref()?;
    if !site_id_allowed(item_site_id, &reader.allowed_site_ids) {
        return None;
    }
    validate_sharepoint_site_url(site_url, &reader.sharepoint_host).ok()?;
    Some(PinnedChannelSite {
        site_url: site_url.clone(),
        reader,
    })
}

async fn resolve_team_guid(
    inputs: &FileFetchInputs<'_>,
    dest: &TeamsDestination,
    service_url: &Url,
) -> Result<String, AttachmentFetchError> {
    if let Some(aad_id) = dest.team_aad_group_id.as_deref()
        && is_guid(aad_id)
    {
        return Ok(aad_id.to_owned());
    }
    let team_id = dest
        .team_id
        .as_deref()
        .ok_or(AttachmentFetchError::NotPermitted)?;
    let details = inputs
        .connector
        .get_team_details(inputs.creds, service_url, team_id)
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?;
    if !is_guid(&details.aad_group_id) {
        return Err(AttachmentFetchError::NotPermitted);
    }
    Ok(details.aad_group_id)
}

async fn resolve_sender_drive(
    inputs: &FileFetchInputs<'_>,
    sender_aad_id: &str,
) -> Result<GraphDrive, AttachmentFetchError> {
    let drive = inputs
        .graph
        .get_user_drive(inputs.creds, sender_aad_id)
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?
        .ok_or(AttachmentFetchError::NotPermitted)?;
    if let Some(owner) = drive.owner_user_id.as_deref()
        && !owner.eq_ignore_ascii_case(sender_aad_id)
    {
        return Err(AttachmentFetchError::NotPermitted);
    }
    Ok(drive)
}

async fn resolve_in_channel_files_folder(
    inputs: &FileFetchInputs<'_>,
    folder: &GraphDriveItem,
    attachment: &Attachment,
) -> Result<Option<PinnedDriveItem>, AttachmentFetchError> {
    let Some(drive_id) = folder.drive_id.as_deref() else {
        return Ok(None);
    };
    let drive_root_url = folder
        .web_url
        .as_deref()
        .and_then(|u| derive_drive_root_web_url(u, folder.name.as_deref()));
    let folder_site_url = folder.web_url.as_deref().and_then(|u| {
        inputs
            .site_reader
            .and_then(|r| extract_pinned_site_url(u, &r.sharepoint_host))
    });

    // 1. Exact lookup by immutable ID in the channel's filesFolder drive.
    match inputs
        .graph
        .get_drive_item_by_id(inputs.creds, drive_id, &attachment.id)
        .await
    {
        Ok(Some(item)) => {
            if validate_resolved_item(&item, drive_id, attachment, true) {
                return Ok(Some(PinnedDriveItem {
                    drive_id: drive_id.to_owned(),
                    drive_web_url: drive_root_url.or_else(|| folder.web_url.clone()),
                    drive_owner_user_id: None,
                    item: fill_missing_site_id(item, folder.site_id.as_deref()),
                    pinned_site_url: folder_site_url,
                }));
            }
            return Ok(None);
        }
        Ok(None) => {}
        Err(err) => return Err(map_fetch_error(err, inputs.transport)),
    }

    // 2. Strictly on 404 ID miss, try credential-free drive-relative path
    //    derived under the verified channel filesFolder webUrl or drive root.
    let Some(locator) = attachment.locator.as_deref() else {
        return Ok(None);
    };
    let rel_segments = drive_root_url
        .as_deref()
        .and_then(|root| derive_drive_relative_segments(locator, root))
        .or_else(|| {
            folder.web_url.as_deref().and_then(|fw| {
                let tail = derive_drive_relative_segments(locator, fw)?;
                let folder_name = folder.name.as_deref()?;
                let mut full = vec![folder_name.to_owned()];
                full.extend(tail);
                Some(full)
            })
        });
    let Some(segments) = rel_segments else {
        return Ok(None);
    };

    let Some(item) = inputs
        .graph
        .get_drive_item_by_relative_path(inputs.creds, drive_id, &segments)
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?
    else {
        return Ok(None);
    };

    if !validate_resolved_item(&item, drive_id, attachment, true) {
        return Ok(None);
    }

    Ok(Some(PinnedDriveItem {
        drive_id: drive_id.to_owned(),
        drive_web_url: drive_root_url.or_else(|| folder.web_url.clone()),
        drive_owner_user_id: None,
        item: fill_missing_site_id(item, folder.site_id.as_deref()),
        pinned_site_url: folder_site_url,
    }))
}

async fn resolve_in_drive(
    inputs: &FileFetchInputs<'_>,
    drive_id: &str,
    drive_web_url: Option<&str>,
    drive_owner_user_id: Option<&str>,
    attachment: &Attachment,
    require_canonical_locator: bool,
) -> Result<Option<PinnedDriveItem>, AttachmentFetchError> {
    // 1. Exact ID lookup (GUID -> listItemUniqueId or opaque driveItem.id).
    match inputs
        .graph
        .get_drive_item_by_id(inputs.creds, drive_id, &attachment.id)
        .await
    {
        Ok(Some(item)) => {
            if validate_resolved_item(&item, drive_id, attachment, require_canonical_locator) {
                return Ok(Some(PinnedDriveItem {
                    drive_id: drive_id.to_owned(),
                    drive_web_url: drive_web_url.map(str::to_owned),
                    drive_owner_user_id: drive_owner_user_id.map(str::to_owned),
                    item,
                    pinned_site_url: None,
                }));
            }
            return Ok(None);
        }
        // Only a 404 ID miss permits drive-relative path fallback; 403/Forbidden
        // or transient failures NEVER fall back to path lookup.
        Ok(None) => {}
        Err(err) => return Err(map_fetch_error(err, inputs.transport)),
    }

    // 2. Credential-free relative path lookup strictly under Graph-verified
    //    drive root webUrl.
    let (Some(locator), Some(root_url)) = (attachment.locator.as_deref(), drive_web_url) else {
        return Ok(None);
    };
    let Some(segments) = derive_drive_relative_segments(locator, root_url) else {
        return Ok(None);
    };
    let Some(item) = inputs
        .graph
        .get_drive_item_by_relative_path(inputs.creds, drive_id, &segments)
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?
    else {
        return Ok(None);
    };

    // Path fallback ALWAYS requires the same immutable identity, drive, and
    // canonical location so a same-name replacement fails.
    if !validate_resolved_item(&item, drive_id, attachment, true) {
        return Ok(None);
    }

    Ok(Some(PinnedDriveItem {
        drive_id: drive_id.to_owned(),
        drive_web_url: Some(root_url.to_owned()),
        drive_owner_user_id: drive_owner_user_id.map(str::to_owned),
        item,
        pinned_site_url: None,
    }))
}

async fn recheck_pinned_item(
    inputs: &FileFetchInputs<'_>,
    pinned: &PinnedDriveItem,
    expected_locator: Option<&str>,
) -> Result<GraphDriveItem, AttachmentFetchError> {
    let rechecked = inputs
        .graph
        .get_drive_item_by_id(inputs.creds, &pinned.drive_id, &pinned.item.id)
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?
        .ok_or(AttachmentFetchError::NotPermitted)?;

    if !item_versions_match(&pinned.item, &rechecked, &pinned.drive_id) {
        return Err(AttachmentFetchError::NotPermitted);
    }
    if let (Some(expected), Some(actual)) = (expected_locator, rechecked.web_url.as_deref())
        && !canonical_url_matches(expected, actual)
    {
        return Err(AttachmentFetchError::NotPermitted);
    }
    Ok(fill_missing_site_id(
        rechecked,
        pinned.item.site_id.as_deref(),
    ))
}

async fn download_pinned_content(
    inputs: &FileFetchInputs<'_>,
    pinned: &PinnedDriveItem,
    rechecked: &GraphDriveItem,
    attachment: &Attachment,
    max_bytes: usize,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    let allowed_hosts = allowed_storage_hosts(
        pinned.drive_web_url.as_deref(),
        rechecked.web_url.as_deref(),
        inputs.site_reader,
    );
    let media = inputs
        .graph
        .download_drive_item_content(
            inputs.creds,
            &pinned.drive_id,
            &rechecked.id,
            &allowed_hosts,
            max_bytes,
        )
        .await
        .map_err(|err| map_fetch_error(err, inputs.transport))?;

    let normalized = normalize_media_type(
        media.content_type.as_deref(),
        rechecked.mime_type.as_deref(),
        &attachment.media_type,
    );
    let name = rechecked
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| attachment.name.clone());

    Ok(FetchedAttachment {
        bytes: media.bytes,
        media_type: normalized,
        name: Some(name),
    })
}

fn fill_missing_site_id(mut item: GraphDriveItem, fallback: Option<&str>) -> GraphDriveItem {
    if item.site_id.is_none() {
        item.site_id = fallback.map(str::to_owned);
    }
    item
}

fn validate_resolved_item(
    item: &GraphDriveItem,
    expected_drive_id: &str,
    attachment: &Attachment,
    require_canonical_locator: bool,
) -> bool {
    if let Some(item_drive) = item.drive_id.as_deref()
        && item_drive != expected_drive_id
    {
        return false;
    }
    if !matches_immutable_identity(item, &attachment.id) {
        return false;
    }
    if require_canonical_locator && let Some(locator) = attachment.locator.as_deref() {
        let Some(web_url) = item.web_url.as_deref() else {
            return false;
        };
        if !canonical_url_matches(locator, web_url) {
            return false;
        }
    }
    true
}

pub(crate) fn matches_immutable_identity(item: &GraphDriveItem, expected_id: &str) -> bool {
    let trimmed = expected_id.trim();
    if trimmed.is_empty() {
        return false;
    }
    if is_guid(trimmed) {
        item.list_item_unique_id
            .as_deref()
            .is_some_and(|uid| uid.eq_ignore_ascii_case(trimmed))
            || item.id.eq_ignore_ascii_case(trimmed)
    } else {
        item.id == trimmed
    }
}

fn item_versions_match(
    initial: &GraphDriveItem,
    rechecked: &GraphDriveItem,
    expected_drive_id: &str,
) -> bool {
    if initial.id != rechecked.id {
        return false;
    }
    if let Some(d) = rechecked.drive_id.as_deref()
        && d != expected_drive_id
    {
        return false;
    }
    if initial.list_item_unique_id != rechecked.list_item_unique_id {
        return false;
    }
    if initial.etag.is_none() && initial.ctag.is_none() {
        return false;
    }
    if initial.etag != rechecked.etag || initial.ctag != rechecked.ctag {
        return false;
    }
    if let (Some(a), Some(b)) = (initial.web_url.as_deref(), rechecked.web_url.as_deref())
        && !canonical_url_matches(a, b)
    {
        return false;
    }
    true
}

/// Derive drive-relative path segments from a credential-free HTTPS item URL
/// strictly under a Graph-verified HTTPS drive root URL. Rejects query strings,
/// fragments, credentials, origin mismatch, traversal (`..`/`.`), and ambiguous
/// percent-encoding (`%2f`, `%5c`, `%00`, double encoding `%25`).
pub(crate) fn derive_drive_relative_segments(
    item_url_raw: &str,
    root_url_raw: &str,
) -> Option<Vec<String>> {
    let item_url = parse_clean_https(item_url_raw)?;
    let root_url = parse_clean_https(root_url_raw)?;

    if !same_origin(&item_url, &root_url) {
        return None;
    }
    if has_ambiguous_path_encoding(item_url.path()) || has_ambiguous_path_encoding(root_url.path())
    {
        return None;
    }

    let root_segs = decode_clean_segments(root_url.path())?;
    let item_segs = decode_clean_segments(item_url.path())?;
    if item_segs.len() <= root_segs.len() {
        return None;
    }
    for (r, i) in root_segs.iter().zip(item_segs.iter()) {
        if !r.eq_ignore_ascii_case(i) {
            return None;
        }
    }

    let tail: Vec<String> = item_segs[root_segs.len()..].to_vec();
    if tail.is_empty()
        || tail.iter().any(|s| {
            s.is_empty() || s == "." || s == ".." || s.contains(['/', '\\', ':', '?', '#'])
        })
    {
        return None;
    }
    Some(tail)
}

fn derive_drive_root_web_url(folder_web_url: &str, folder_name: Option<&str>) -> Option<String> {
    let folder_name = folder_name?.trim();
    if folder_name.is_empty() {
        return None;
    }
    let parsed = parse_clean_https(folder_web_url)?;
    let segs = decode_clean_segments(parsed.path())?;
    let last = segs.last()?;
    if !last.eq_ignore_ascii_case(folder_name) {
        return None;
    }
    let host = parsed.host_str()?;
    let prefix = &segs[..segs.len() - 1];
    let encoded_path: Result<Vec<String>, ProtocolError> = prefix
        .iter()
        .map(|s| teams_protocol::encode_segment(s))
        .collect();
    let encoded_path = encoded_path.ok()?.join("/");
    Some(format!("https://{host}/{encoded_path}"))
}

pub(crate) fn extract_pinned_site_url(web_url: &str, expected_host: &str) -> Option<String> {
    let validated = validate_sharepoint_site_url(web_url, expected_host).ok()?;
    let host = validated.host_str()?;
    let segs = decode_clean_segments(validated.path())?;
    let candidate = if segs.len() >= 2
        && (segs[0].eq_ignore_ascii_case("sites") || segs[0].eq_ignore_ascii_case("teams"))
    {
        let p0 = teams_protocol::encode_segment(&segs[0]).ok()?;
        let p1 = teams_protocol::encode_segment(&segs[1]).ok()?;
        format!("https://{host}/{p0}/{p1}")
    } else {
        format!("https://{host}")
    };
    validate_sharepoint_site_url(&candidate, expected_host).ok()?;
    Some(candidate)
}

pub(crate) fn site_id_allowed(item_site_id: &str, allowed_site_ids: &[String]) -> bool {
    let trimmed = item_site_id.trim();
    if trimmed.is_empty() {
        return false;
    }
    let composite_site_guid = trimmed.split(',').nth(1).map(str::trim);
    allowed_site_ids.iter().any(|allowed| {
        let a = allowed.trim();
        !a.is_empty()
            && (trimmed.eq_ignore_ascii_case(a)
                || composite_site_guid.is_some_and(|g| g.eq_ignore_ascii_case(a)))
    })
}

fn allowed_storage_hosts(
    drive_web_url: Option<&str>,
    item_web_url: Option<&str>,
    site_reader: Option<&SiteReaderConfig>,
) -> Vec<String> {
    let mut hosts = Vec::new();
    for raw in [drive_web_url, item_web_url].into_iter().flatten() {
        if let Ok(url) = Url::parse(raw)
            && url.scheme() == "https"
            && let Some(host) = url.host_str()
            && is_approved_sharepoint_host(host)
        {
            let lower = host.to_ascii_lowercase();
            if !hosts.contains(&lower) {
                hosts.push(lower);
            }
        }
    }
    if let Some(reader) = site_reader {
        let lower = reader.sharepoint_host.to_ascii_lowercase();
        if is_approved_sharepoint_host(&lower) && !hosts.contains(&lower) {
            hosts.push(lower);
        }
    }
    hosts
}

fn canonical_url_matches(a_raw: &str, b_raw: &str) -> bool {
    let (Some(a), Some(b)) = (parse_clean_https(a_raw), parse_clean_https(b_raw)) else {
        return false;
    };
    if !same_origin(&a, &b) {
        return false;
    }
    if has_ambiguous_path_encoding(a.path()) || has_ambiguous_path_encoding(b.path()) {
        return false;
    }
    let (Some(sa), Some(sb)) = (
        decode_clean_segments(a.path()),
        decode_clean_segments(b.path()),
    ) else {
        return false;
    };
    sa.len() == sb.len()
        && sa
            .iter()
            .zip(sb.iter())
            .all(|(x, y)| x.eq_ignore_ascii_case(y))
}

fn parse_clean_https(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    url.host_str()?;
    Some(url)
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str()
            .zip(b.host_str())
            .is_some_and(|(x, y)| x.eq_ignore_ascii_case(y))
        && a.port_or_known_default() == b.port_or_known_default()
}

fn has_ambiguous_path_encoding(raw_path: &str) -> bool {
    if raw_path.contains('\\') {
        return true;
    }
    let bytes = raw_path.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return true;
            }
            let h1 = bytes[i + 1];
            let h2 = bytes[i + 2];
            if !h1.is_ascii_hexdigit() || !h2.is_ascii_hexdigit() {
                return true;
            }
            let pair = [h1.to_ascii_lowercase(), h2.to_ascii_lowercase()];
            // Reject encoded slash (%2f), backslash (%5c), NUL (%00), and
            // double-encoding (%25).
            if matches!(&pair, b"2f" | b"5c" | b"00" | b"25") {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

fn decode_clean_segments(raw_path: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for raw_seg in raw_path.split('/') {
        if raw_seg.is_empty() {
            continue;
        }
        let decoded = percent_decode_utf8(raw_seg)?;
        if decoded.is_empty() || decoded == "." || decoded == ".." || decoded.contains(['/', '\\'])
        {
            return None;
        }
        out.push(decoded);
    }
    Some(out)
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_nibble(*bytes.get(i + 1)?)?;
            let lo = hex_nibble(*bytes.get(i + 2)?)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn normalize_media_type(
    http_content_type: Option<&str>,
    item_mime_type: Option<&str>,
    attachment_media_type: &str,
) -> Option<String> {
    let clean = |raw: &str| -> Option<String> {
        let base = raw.split(';').next()?.trim().to_ascii_lowercase();
        (!base.is_empty() && base.contains('/')).then_some(base)
    };
    let http_ct = http_content_type.and_then(clean);
    let item_ct = item_mime_type.and_then(clean);
    let att_ct = clean(attachment_media_type);

    match http_ct {
        Some(ct) if ct != "application/octet-stream" => Some(ct),
        other => item_ct.or(att_ct).or(other),
    }
}
