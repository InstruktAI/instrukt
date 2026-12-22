//! Telegram attachment extraction, strict `file_path` validation, and bounded
//! post-admission file downloads (`telegram-conversations` spec).

use http::header::CONTENT_LENGTH;
use instrukt_connector::{
    Attachment, AttachmentFetchError, CallMode, ConnectorError, FetchedAttachment,
};
use instrukt_outside::http::{
    BodyReadError, Judgment, judge_response, read_bounded_body, send_metered,
};
use instrukt_outside::{Attempted, ChargeRule, Settings, Tried};

use crate::_api::{FILE_DOWNLOAD_TIMEOUT, GetFileRejected, TelegramApi, TgMessage, TgPhotoSize};
use crate::_outside::{TelegramError, classify_reqwest_error, method_key};

/// Telegram Bot API's hard file download limit (20 MiB).
pub(crate) const TELEGRAM_MAX_DOWNLOAD_BYTES: usize = 20 * 1024 * 1024;

/// Extract credential-free provider-neutral attachments from a Telegram
/// message (`voice`, `audio`, `document`, and largest `photo`).
///
/// The `locator` carries only Telegram's opaque `file_id` — never a
/// token-bearing download URL.
pub(crate) fn extract_attachments(message: &TgMessage) -> Vec<Attachment> {
    let mut attachments = Vec::new();

    if let Some(voice) = &message.voice {
        let id = non_empty(&voice.file_unique_id)
            .unwrap_or(&voice.file_id)
            .to_owned();
        let media_type = voice
            .mime_type
            .as_deref()
            .and_then(non_empty)
            .unwrap_or("audio/ogg")
            .to_owned();
        attachments.push(Attachment {
            id,
            name: "voice.ogg".to_owned(),
            media_type,
            size: voice.file_size,
            locator: Some(voice.file_id.clone()),
        });
    }

    if let Some(audio) = &message.audio {
        let id = non_empty(&audio.file_unique_id)
            .unwrap_or(&audio.file_id)
            .to_owned();
        let media_type = audio
            .mime_type
            .as_deref()
            .and_then(non_empty)
            .unwrap_or("audio/mpeg")
            .to_owned();
        let name = audio
            .file_name
            .as_deref()
            .and_then(non_empty)
            .unwrap_or("audio.mp3")
            .to_owned();
        attachments.push(Attachment {
            id,
            name,
            media_type,
            size: audio.file_size,
            locator: Some(audio.file_id.clone()),
        });
    }

    if let Some(doc) = &message.document {
        let id = non_empty(&doc.file_unique_id)
            .unwrap_or(&doc.file_id)
            .to_owned();
        let media_type = doc
            .mime_type
            .as_deref()
            .and_then(non_empty)
            .unwrap_or("application/octet-stream")
            .to_owned();
        let name = doc
            .file_name
            .as_deref()
            .and_then(non_empty)
            .unwrap_or("document")
            .to_owned();
        attachments.push(Attachment {
            id,
            name,
            media_type,
            size: doc.file_size,
            locator: Some(doc.file_id.clone()),
        });
    }

    if let Some(photos) = &message.photo
        && let Some(best) = select_largest_photo(photos)
    {
        let id = non_empty(&best.file_unique_id)
            .unwrap_or(&best.file_id)
            .to_owned();
        attachments.push(Attachment {
            id,
            name: "photo.jpg".to_owned(),
            media_type: "image/jpeg".to_owned(),
            size: best.file_size,
            locator: Some(best.file_id.clone()),
        });
    }

    attachments
}

fn non_empty(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn select_largest_photo(photos: &[TgPhotoSize]) -> Option<&TgPhotoSize> {
    photos.iter().max_by_key(|p| {
        (
            p.file_size.unwrap_or(0),
            u64::from(p.width).saturating_mul(u64::from(p.height)),
        )
    })
}

/// Strictly validate Telegram's returned `file_path` so it is a safe relative
/// path appended under `/file/bot<token>/` with no traversal, scheme, query,
/// fragment, backslash, or control characters.
pub(crate) fn validate_file_path(raw: &str) -> Option<&str> {
    let path = raw.trim();
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains("://")
        || path
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '?' | '#' | '@' | '\n' | '\r'))
    {
        return None;
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
    }
    Some(path)
}

#[derive(Debug)]
enum DownloadOutcome {
    Bytes(Vec<u8>),
    TooLarge,
    NotPermitted,
}

/// Resolve `file_id` via `getFile` and stream bytes from Telegram's fixed file
/// endpoint under `min(max_bytes, 20 MiB)` with redirects disabled and strict
/// bot-token redaction.
pub(crate) async fn fetch_attachment(
    api: &TelegramApi,
    attachment: &Attachment,
    max_bytes: usize,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    let effective_max = max_bytes.min(TELEGRAM_MAX_DOWNLOAD_BYTES);
    if attachment
        .size
        .is_some_and(|size| size > effective_max as u64)
    {
        return Err(AttachmentFetchError::TooLarge);
    }

    let file_id = attachment
        .locator
        .as_deref()
        .and_then(non_empty)
        .or_else(|| non_empty(&attachment.id))
        .ok_or(AttachmentFetchError::NotPermitted)?;

    let file = match api.get_file_raw(file_id).await {
        Ok(Ok(file)) => file,
        Ok(Err(GetFileRejected::TooLarge)) => return Err(AttachmentFetchError::TooLarge),
        Ok(Err(GetFileRejected::NotPermitted)) => return Err(AttachmentFetchError::NotPermitted),
        Err(err) => return Err(AttachmentFetchError::Unavailable(ConnectorError::from(err))),
    };

    if file
        .file_size
        .is_some_and(|size| size > effective_max as u64)
    {
        return Err(AttachmentFetchError::TooLarge);
    }

    let Some(file_path) = file.file_path.as_deref().and_then(validate_file_path) else {
        return Err(AttachmentFetchError::NotPermitted);
    };

    let url = api
        .endpoint
        .file_url(&api.bot_token, file_path)
        .map_err(|_| AttachmentFetchError::NotPermitted)?;

    let outcome = match api.endpoint.mode {
        CallMode::OneShot => match download_once(api, &url, effective_max).await {
            Tried::Done(outcome) => outcome,
            Tried::Unavailable(_, err) | Tried::Defect(err) => {
                return Err(AttachmentFetchError::Unavailable(ConnectorError::from(err)));
            }
        },
        CallMode::LongLived => {
            let key = method_key(&api.company, &api.connector, "file.download");
            let settings = Settings::default();
            let attempted = api
                .endpoint
                .gate
                .attempt_async(&key, &settings, || download_once(api, &url, effective_max))
                .await;
            match attempted {
                Attempted::Done(outcome) => outcome,
                Attempted::Defect(err) => {
                    return Err(AttachmentFetchError::Unavailable(ConnectorError::from(err)));
                }
                Attempted::Wait { wait, error } => {
                    return Err(AttachmentFetchError::Unavailable(ConnectorError::waiting(
                        error
                            .map(|err| err.to_string())
                            .unwrap_or_else(|| "Telegram file download unavailable".to_owned()),
                        wait,
                    )));
                }
            }
        }
    };

    match outcome {
        DownloadOutcome::Bytes(bytes) => Ok(FetchedAttachment {
            bytes,
            media_type: Some(attachment.media_type.clone()),
            name: Some(attachment.name.clone()),
        }),
        DownloadOutcome::TooLarge => Err(AttachmentFetchError::TooLarge),
        DownloadOutcome::NotPermitted => Err(AttachmentFetchError::NotPermitted),
    }
}

async fn download_once(
    api: &TelegramApi,
    url: &url::Url,
    max_bytes: usize,
) -> Tried<DownloadOutcome, TelegramError> {
    let request = api.client.get(url.clone()).timeout(FILE_DOWNLOAD_TIMEOUT);
    let response = match send_metered(
        request,
        &api.endpoint.meter,
        &api.call_key(),
        ChargeRule::AllCharged,
    )
    .await
    {
        Ok(resp) => resp,
        Err(err) => return classify_reqwest_error("file.download", err),
    };

    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let received_at = api.endpoint.gate.now();

    if (300..400).contains(&status) || matches!(status, 401 | 403 | 404) {
        return Tried::Done(DownloadOutcome::NotPermitted);
    }

    if status >= 400 {
        let judgment = judge_response(status, &headers, received_at, None, &Settings::default());
        let err = TelegramError::Api {
            method: "file.download".to_owned(),
            cause: format!("HTTP {status}"),
        };
        return match judgment {
            Judgment::Unavailable(wait) => Tried::Unavailable(wait, err),
            Judgment::Defect | Judgment::Success => Tried::Defect(err),
        };
    }

    if let Some(len) = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        && len > max_bytes as u64
    {
        return Tried::Done(DownloadOutcome::TooLarge);
    }

    match read_bounded_body(response, max_bytes).await {
        Ok(bytes) => Tried::Done(DownloadOutcome::Bytes(bytes)),
        Err(BodyReadError::TooLarge { .. }) => Tried::Done(DownloadOutcome::TooLarge),
        Err(BodyReadError::Transport(err)) => classify_reqwest_error("file.download", err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_relative_file_paths_and_rejects_traversal_or_urls() {
        assert_eq!(
            validate_file_path("voice/file_42.oga"),
            Some("voice/file_42.oga")
        );
        assert_eq!(
            validate_file_path("photos/file_1.jpg"),
            Some("photos/file_1.jpg")
        );
        for bad in [
            "",
            "/etc/passwd",
            "../secret",
            "voice/../secret",
            "voice//file.ogg",
            "https://evil.example/file.ogg",
            "voice/file.ogg?token=1",
            "voice/file.ogg#frag",
            "voice\\file.ogg",
            "voice/file\n.ogg",
        ] {
            assert_eq!(
                validate_file_path(bad),
                None,
                "expected rejection for {bad:?}"
            );
        }
    }
}
