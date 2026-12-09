//! Slack attachment extraction, strict file-host admission, and bounded
//! private-file downloads (`project/instrukt/spec/feature/company/slack-connector`).
use instrukt_connector::{Attachment, AttachmentFetchError, ConnectorError, FetchedAttachment};
use instrukt_outside::http::{
    BodyReadError, Judgment, judge_reqwest_error, judge_response, read_bounded_body, send_metered,
};
use instrukt_outside::{Attempted, ChargeRule, Settings, Tried};
use serde_json::Value;
use url::Url;

use crate::_outside::token_key;
use crate::{SlackApi, SlackEndpoint, SlackError, slack_failed};

const FILES_INFO_NOT_PERMITTED: [&str; 6] = [
    "missing_scope",
    "file_not_found",
    "file_deleted",
    "not_in_channel",
    "access_denied",
    "cant_view_file",
];

/// Extract provider-neutral attachments from a raw Slack message or event JSON
/// (`files[]`). Shared by live Socket Mode and read-back history recovery so
/// both paths produce identical attachment metadata.
pub(crate) fn extract_attachments(event: &Value) -> Vec<Attachment> {
    let Some(files) = event.get("files").and_then(Value::as_array) else {
        return Vec::new();
    };
    files
        .iter()
        .filter_map(|entry| {
            let id = non_empty_str(entry.get("id"))?.to_owned();
            let name = non_empty_str(entry.get("name"))
                .or_else(|| non_empty_str(entry.get("title")))
                .unwrap_or(&id)
                .to_owned();
            let subtype = non_empty_str(entry.get("subtype"));
            let mimetype = non_empty_str(entry.get("mimetype"));
            let filetype = non_empty_str(entry.get("filetype"));
            let media_type = normalize_media_type(subtype, mimetype, filetype);
            let size = entry.get("size").and_then(Value::as_u64);
            let locator = non_empty_str(entry.get("url_private_download"))
                .or_else(|| non_empty_str(entry.get("url_private")))
                .map(str::to_owned);
            Some(Attachment {
                id,
                name,
                media_type,
                size,
                locator,
            })
        })
        .collect()
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Normalize Slack's file MIME type. Some Slack clients emit `video/mp4` or
/// `video/webm` for native voice clips tagged with `subtype: "slack_audio"`;
/// normalize those to `audio/*` so company-core routes voice clips to
/// transcription while keeping ordinary `video/*` files non-audio.
fn normalize_media_type(
    subtype: Option<&str>,
    mimetype: Option<&str>,
    filetype: Option<&str>,
) -> String {
    if subtype.is_some_and(|s| s.eq_ignore_ascii_case("slack_audio")) {
        if let Some(mime) = mimetype
            && starts_with_ignore_ascii_case(mime, "audio/")
        {
            return mime.to_owned();
        }
        if mimetype.is_some_and(|m| m.eq_ignore_ascii_case("video/webm"))
            || filetype.is_some_and(|f| f.eq_ignore_ascii_case("webm"))
        {
            return "audio/webm".to_owned();
        }
        return "audio/mp4".to_owned();
    }
    mimetype
        .map(str::to_owned)
        .unwrap_or_else(|| "application/octet-stream".to_owned())
}

fn starts_with_ignore_ascii_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Enforces Slack's file-download security rule: bot credentials go only to
/// `https://files.slack.com` in production (or a loopback stand-in when
/// `INSTRUKT_SLACK_API_URL` is configured), never with embedded userinfo.
pub(crate) fn admits_file_url(endpoint: &SlackEndpoint, raw: &str) -> bool {
    let Ok(parsed) = Url::parse(raw.trim()) else {
        return false;
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    if endpoint.local {
        return matches!(parsed.scheme(), "http" | "https")
            && matches!(
                parsed.host_str(),
                Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
            );
    }
    parsed.scheme() == "https" && parsed.host_str() == Some("files.slack.com")
}

#[derive(Debug)]
enum DownloadError {
    TooLarge,
    NotPermitted,
    Transport(String),
    Status(u16),
}

/// Fetch one Slack file's bytes under `max_bytes`, enforcing `admits_file_url`,
/// `follow_redirects: false`, upfront and streaming size caps, and `Gate`
/// judgment for transient failures.
pub(crate) async fn fetch_attachment(
    api: &SlackApi,
    attachment: &Attachment,
    max_bytes: usize,
) -> Result<FetchedAttachment, AttachmentFetchError> {
    if attachment.size.is_some_and(|size| size > max_bytes as u64) {
        return Err(AttachmentFetchError::TooLarge);
    }
    let url = match attachment
        .locator
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(locator) => locator.to_owned(),
        None => resolve_file_url(api, &attachment.id, max_bytes).await?,
    };
    if !admits_file_url(&api.endpoint, &url) {
        return Err(AttachmentFetchError::NotPermitted);
    }

    let gate = &api.endpoint.gate;
    let key = token_key(&api.company, &api.connector, false).item("files.download");
    let settings = Settings::default();
    let attempted = gate
        .attempt_async(&key, &settings, || async {
            let request = api
                .download_client
                .get(&url)
                .bearer_auth(&api.bot_token.token_value.0);
            let response = match send_metered(
                request,
                &api.endpoint.meter,
                &api.call_key(),
                ChargeRule::AllCharged,
            )
            .await
            {
                Ok(response) => response,
                Err(error) => {
                    let scrubbed = error.without_url();
                    return match judge_reqwest_error(&scrubbed, &settings) {
                        Judgment::Unavailable(unavailable) => Tried::Unavailable(
                            unavailable,
                            DownloadError::Transport(scrubbed.to_string()),
                        ),
                        Judgment::Defect | Judgment::Success => {
                            Tried::Defect(DownloadError::NotPermitted)
                        }
                    };
                }
            };
            let received_at = gate.now();
            let status = response.status().as_u16();
            if (300..400).contains(&status) || matches!(status, 401 | 403 | 404 | 410) {
                return Tried::Defect(DownloadError::NotPermitted);
            }
            if status == 200 {
                let content_type = response
                    .headers()
                    .get(http::header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .map(|raw| raw.split(';').next().unwrap_or(raw).trim().to_owned())
                    .filter(|ct| !ct.is_empty());
                if content_type
                    .as_deref()
                    .is_some_and(|ct| starts_with_ignore_ascii_case(ct, "text/html"))
                {
                    // Slack returns an HTML login page with HTTP 200 when a
                    // redirect to sign-in is served or `files:read` is absent.
                    return Tried::Defect(DownloadError::NotPermitted);
                }
                if response
                    .content_length()
                    .is_some_and(|len| len > max_bytes as u64)
                {
                    return Tried::Defect(DownloadError::TooLarge);
                }
                return match read_bounded_body(response, max_bytes).await {
                    Ok(bytes) => Tried::Done(FetchedAttachment {
                        bytes,
                        media_type: content_type,
                        name: Some(attachment.name.clone()),
                    }),
                    Err(BodyReadError::TooLarge { .. }) => Tried::Defect(DownloadError::TooLarge),
                    Err(BodyReadError::Transport(error)) => {
                        match judge_reqwest_error(&error, &settings) {
                            Judgment::Unavailable(unavailable) => Tried::Unavailable(
                                unavailable,
                                DownloadError::Transport(error.to_string()),
                            ),
                            Judgment::Defect | Judgment::Success => {
                                Tried::Defect(DownloadError::NotPermitted)
                            }
                        }
                    }
                };
            }
            match judge_response(status, response.headers(), received_at, None, &settings) {
                Judgment::Unavailable(unavailable) => {
                    Tried::Unavailable(unavailable, DownloadError::Status(status))
                }
                Judgment::Defect | Judgment::Success => Tried::Defect(DownloadError::NotPermitted),
            }
        })
        .await;

    match attempted {
        Attempted::Done(fetched) => Ok(fetched),
        Attempted::Defect(DownloadError::TooLarge) => Err(AttachmentFetchError::TooLarge),
        Attempted::Defect(_) => Err(AttachmentFetchError::NotPermitted),
        Attempted::Wait { wait, error } => {
            let cause = match error {
                Some(DownloadError::Transport(msg)) => format!("Slack files.download: {msg}"),
                Some(DownloadError::Status(status)) => {
                    format!("Slack files.download: HTTP {status}")
                }
                _ => "Slack files.download".into(),
            };
            Err(AttachmentFetchError::Unavailable(ConnectorError::waiting(
                cause, wait,
            )))
        }
    }
}

/// Explicit fallback when an attachment reference omitted its private download
/// URL (for example a minimal Slack stub): resolve it via `files.info`.
async fn resolve_file_url(
    api: &SlackApi,
    file_id: &str,
    max_bytes: usize,
) -> Result<String, AttachmentFetchError> {
    let body = match api.read("files.info", &[("file", file_id)]).await {
        Ok(body) => body,
        Err(SlackError::Api { cause, .. })
            if FILES_INFO_NOT_PERMITTED.contains(&cause.as_str()) =>
        {
            return Err(AttachmentFetchError::NotPermitted);
        }
        Err(error @ SlackError::Unavailable { .. }) => {
            return Err(AttachmentFetchError::Unavailable(slack_failed(error)));
        }
        Err(_) => return Err(AttachmentFetchError::NotPermitted),
    };
    let file = &body["file"];
    if file
        .get("size")
        .and_then(Value::as_u64)
        .is_some_and(|size| size > max_bytes as u64)
    {
        return Err(AttachmentFetchError::TooLarge);
    }
    non_empty_str(file.get("url_private_download"))
        .or_else(|| non_empty_str(file.get("url_private")))
        .map(str::to_owned)
        .ok_or(AttachmentFetchError::NotPermitted)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use instrukt_outside::{Gate, Report};
    use jiff::Timestamp;
    use serde_json::json;

    use super::{admits_file_url, extract_attachments};
    use crate::SlackEndpoint;

    fn gate() -> Gate {
        let now: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
        let base = Instant::now();
        Gate::new(
            Arc::new(move || now),
            Arc::new(move || base),
            Report::to(|_| {}),
        )
    }

    fn endpoint(local_url: Option<&str>) -> SlackEndpoint {
        SlackEndpoint::from_lookup(&|_| local_url.map(str::to_owned), gate()).unwrap()
    }

    #[test]
    fn extract_attachments_normalizes_slack_audio_and_keeps_regular_video() {
        let event = json!({
            "files": [
                {
                    "id": "FVOICE1",
                    "name": "voice_clip.m4a",
                    "subtype": "slack_audio",
                    "mimetype": "video/mp4",
                    "filetype": "m4a",
                    "size": 4096,
                    "url_private_download": "https://files.slack.com/files-pri/T1-FVOICE1/download/voice_clip.m4a"
                },
                {
                    "id": "FVOICE2",
                    "title": "webm clip",
                    "subtype": "slack_audio",
                    "mimetype": "video/webm",
                    "size": 2048,
                    "url_private": "https://files.slack.com/files-pri/T1-FVOICE2/clip.webm"
                },
                {
                    "id": "FVIDEO",
                    "name": "demo.mp4",
                    "mimetype": "video/mp4",
                    "size": 99999
                },
                {
                    "id": "FDOC",
                    "name": "invoice.pdf",
                    "mimetype": "application/pdf"
                }
            ]
        });
        let attachments = extract_attachments(&event);
        assert_eq!(attachments.len(), 4);
        assert_eq!(attachments[0].id, "FVOICE1");
        assert_eq!(attachments[0].name, "voice_clip.m4a");
        assert_eq!(attachments[0].media_type, "audio/mp4");
        assert_eq!(attachments[0].size, Some(4096));
        assert_eq!(
            attachments[0].locator.as_deref(),
            Some("https://files.slack.com/files-pri/T1-FVOICE1/download/voice_clip.m4a")
        );
        assert_eq!(attachments[1].name, "webm clip");
        assert_eq!(attachments[1].media_type, "audio/webm");
        assert_eq!(attachments[2].media_type, "video/mp4");
        assert_eq!(attachments[3].media_type, "application/pdf");
        assert_eq!(attachments[3].size, None);
    }

    #[test]
    fn admits_file_url_enforces_slack_host_https_and_no_userinfo() {
        let prod = endpoint(None);
        assert!(admits_file_url(
            &prod,
            "https://files.slack.com/files-pri/T1-F1/download/a.m4a"
        ));
        assert!(!admits_file_url(
            &prod,
            "http://files.slack.com/files-pri/T1-F1/download/a.m4a"
        ));
        assert!(!admits_file_url(
            &prod,
            "https://user:pass@files.slack.com/files-pri/T1-F1/download/a.m4a"
        ));
        assert!(!admits_file_url(
            &prod,
            "https://files.slack.com.evil.example/a.m4a"
        ));
        assert!(!admits_file_url(&prod, "http://127.0.0.1:8080/a.m4a"));

        let local = endpoint(Some("http://127.0.0.1:9999"));
        assert!(admits_file_url(&local, "http://127.0.0.1:9999/files/a.m4a"));
        assert!(admits_file_url(&local, "http://localhost:9999/files/a.m4a"));
        assert!(!admits_file_url(
            &local,
            "http://user@127.0.0.1:9999/files/a.m4a"
        ));
        assert!(!admits_file_url(&local, "https://files.slack.com/a.m4a"));
    }
}
