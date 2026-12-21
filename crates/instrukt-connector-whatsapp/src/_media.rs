//! Bounded, two-step Meta WhatsApp Cloud API media attachment retrieval:
//! 1. `GET /{api_version}/{media_id}?phone_number_id={phone_number_id}` with
//!    Meta bearer auth to obtain temporary download URL, MIME type, and
//!    `file_size`. Refuses upfront when `file_size > max_bytes`.
//! 2. Validate the returned URL strictly via [`validate_approved_media_url`]
//!    (HTTPS only, no credentials, no IP literal, approved Meta CDN host
//!    suffix) BEFORE any loopback test rewrite, then stream-download under
//!    `max_bytes` with redirects disabled.
//!
//! Temporary Meta media URLs and bearer tokens never enter error messages,
//! logs, or persisted records.

use instrukt_connector::{
    Attachment, AttachmentFetchError, ConnectorError, FetchedAttachment, RequestContext,
};
use serde::Deserialize;
use url::Url;

use crate::_declaration::is_valid_media_id;
use crate::_intake::parse_verified_destination;
use crate::_outside::{
    GRAPH_API_ORIGIN, MediaDownloadResponse, parse_graph_error, validate_approved_media_url,
};
use crate::OutboundConfig;

#[derive(Deserialize)]
struct MediaMetadataResponse {
    url: Option<String>,
    mime_type: Option<String>,
    file_size: Option<u64>,
}

pub(crate) async fn fetch_media_attachment(
    cfg: OutboundConfig<'_>,
    conversation: &str,
    attachment: &Attachment,
    max_bytes: usize,
    context: RequestContext<'_>,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    if parse_verified_destination(
        cfg.canonical_registration,
        cfg.phone_number_id,
        conversation,
        context,
    )
    .is_err()
    {
        return Err(AttachmentFetchError::NotPermitted);
    }

    let media_id = attachment
        .locator
        .as_deref()
        .unwrap_or(&attachment.id)
        .trim();
    if !is_valid_media_id(media_id) {
        return Err(AttachmentFetchError::NotPermitted);
    }

    if attachment.size.is_some_and(|sz| sz > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }

    let mut meta_url = Url::parse(&format!(
        "{GRAPH_API_ORIGIN}/{}/{media_id}",
        cfg.api_version
    ))
    .map_err(|_| AttachmentFetchError::NotPermitted)?;
    meta_url
        .query_pairs_mut()
        .append_pair("phone_number_id", cfg.phone_number_id);

    let meta_resp = cfg
        .transport
        .request_json(
            "media.metadata",
            reqwest::Method::GET,
            &meta_url,
            cfg.access_token,
            None,
        )
        .await
        .map_err(AttachmentFetchError::Unavailable)?;

    if !(200..300).contains(&meta_resp.status) {
        let err = parse_graph_error(meta_resp.status, &meta_resp.body);
        if err.is_auth_failure() || meta_resp.status == 403 || meta_resp.status == 404 {
            return Err(AttachmentFetchError::NotPermitted);
        }
        return Err(AttachmentFetchError::Unavailable(ConnectorError::new(
            format!(
                "Meta media metadata lookup failed (HTTP {}): {}",
                err.status, err.message
            ),
        )));
    }

    let meta: MediaMetadataResponse = serde_json::from_slice(&meta_resp.body).map_err(|_| {
        AttachmentFetchError::Unavailable(ConnectorError::new(
            "Meta media metadata response was malformed",
        ))
    })?;

    if meta.file_size.is_some_and(|sz| sz > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }

    let raw_url = meta
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or(AttachmentFetchError::NotPermitted)?;

    // Strictly validate Meta CDN origin BEFORE any loopback test rewrite.
    let approved_url =
        validate_approved_media_url(raw_url).map_err(|_| AttachmentFetchError::NotPermitted)?;

    match cfg
        .transport
        .download_media(&approved_url, cfg.access_token, max_bytes)
        .await
        .map_err(AttachmentFetchError::Unavailable)?
    {
        MediaDownloadResponse::Ok {
            bytes,
            content_type,
        } => {
            if bytes.len() > max_bytes {
                return Err(AttachmentFetchError::TooLarge);
            }
            Ok(FetchedAttachment {
                bytes,
                media_type: content_type.or(meta.mime_type),
                name: Some(attachment.name.clone()),
            })
        }
        MediaDownloadResponse::TooLarge => Err(AttachmentFetchError::TooLarge),
        MediaDownloadResponse::NotPermitted => Err(AttachmentFetchError::NotPermitted),
        MediaDownloadResponse::HttpError(err) => {
            if err.is_auth_failure() || err.status == 403 || err.status == 404 {
                Err(AttachmentFetchError::NotPermitted)
            } else {
                Err(AttachmentFetchError::Unavailable(ConnectorError::new(
                    format!(
                        "Meta media download failed (HTTP {}): {}",
                        err.status, err.message
                    ),
                )))
            }
        }
    }
}
