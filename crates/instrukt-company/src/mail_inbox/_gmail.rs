//! Narrow read-only Gmail v1 REST client over `instrukt-outside`'s metered
//! single-send transport
//! (`project/instrukt/adr/0014-direct-gmail-rest-client-for-company-inboxes`,
//! `project/instrukt/spec/feature/company/mail-arrival-events`).
//!
//! Exposes strictly five read-only operations: `watch`, `list_history`,
//! `list_recent_inbox_messages`, `get_profile_history_id`, `get_message`, and
//! `get_attachment_bytes`. Zero send, draft, modify, or delete endpoints exist.

use std::collections::BTreeSet;
use std::time::Duration;

use base64::Engine as _;
use instrukt_outside::http::{
    ClientConfig, build_direct_single_send_client, read_bounded_body, send_metered,
};
use instrukt_outside::{CallKey, CallMeter, ChargeRule};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::_oauth::is_loopback_http_url;
use super::_pdf::MAX_PDF_BYTES;

/// Percent-encoding set for Gmail URL path segments: keeps ASCII alphanumerics,
/// `-`, and `_` (the full Gmail base64url message/attachment ID alphabet) intact
/// while encoding `/`, `?`, `#`, `%`, spaces, and any path-traversal characters.
const GMAIL_PATH_SEGMENT_SET: &percent_encoding::AsciiSet =
    &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'_');

/// Optional loopback-only override for the Gmail REST API base URL in local tests.
pub const GMAIL_API_URL_ENV: &str = "INSTRUKT_GMAIL_API_URL";

const GMAIL_API_BASE: &str = "https://gmail.googleapis.com/gmail/v1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_JSON_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Base64 encoding inflates 25 MiB binary by ~33% plus JSON wrapper overhead.
const MAX_ATTACHMENT_RESPONSE_BYTES: usize = (MAX_PDF_BYTES * 4) / 3 + 64 * 1024;
const MAX_HISTORY_PAGES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GmailError {
    Unauthorized,
    NotFound,
    HistoryExpired,
    TooLarge,
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchResult {
    pub history_id: String,
    pub expiration: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryDelta {
    pub message_ids: Vec<String>,
    pub latest_history_id: String,
}

/// Sanitized structural representation of one MIME part (no raw filenames,
/// no sender, no subject, no raw bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessagePartMeta {
    pub part_id: String,
    pub media_type: String,
    pub size_bytes: u64,
    pub pdf_eligible: bool,
    #[serde(skip_serializing)]
    pub attachment_id: Option<String>,
    #[serde(skip_serializing)]
    pub inline_data: Option<String>,
}

/// Parsed MIME structure of one fetched Gmail message.
#[derive(Debug, Clone)]
pub struct ParsedGmailMessage {
    pub id: String,
    pub plain_body: Option<String>,
    pub html_body: Option<String>,
    pub parts: Vec<MessagePartMeta>,
}

fn api_base() -> Result<String, GmailError> {
    match std::env::var(GMAIL_API_URL_ENV) {
        Ok(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim().trim_end_matches('/');
            if !is_loopback_http_url(trimmed) {
                return Err(GmailError::Unavailable(
                    "INSTRUKT_GMAIL_API_URL must be a loopback http URL".into(),
                ));
            }
            Ok(trimmed.to_owned())
        }
        _ => Ok(GMAIL_API_BASE.to_owned()),
    }
}

fn build_client() -> Result<reqwest::Client, GmailError> {
    build_direct_single_send_client(&ClientConfig {
        connect_timeout: CONNECT_TIMEOUT,
        request_timeout: REQUEST_TIMEOUT,
        follow_redirects: false,
        ..ClientConfig::default()
    })
    .map_err(|_| GmailError::Unavailable("failed creating Gmail HTTP client".into()))
}

fn map_status_error(status: reqwest::StatusCode, is_history: bool) -> GmailError {
    match status.as_u16() {
        401 | 403 => GmailError::Unauthorized,
        404 if is_history => GmailError::HistoryExpired,
        404 => GmailError::NotFound,
        code => GmailError::Unavailable(format!("Gmail API returned HTTP {code}")),
    }
}

/// Calls `POST /users/me/watch` to register or renew push notifications for
/// `topic_name` and `label_ids`.
pub fn watch(
    access_token: &str,
    topic_name: &str,
    label_ids: &[String],
    meter: &CallMeter,
) -> Result<WatchResult, GmailError> {
    let base = api_base()?;
    let client = build_client()?;
    let url = format!("{base}/users/me/watch");
    let scope = instrukt_outside::http::origin_scope(&base);
    let call_key = CallKey::new("gmail", scope, "mail_inbox.gmail.watch");
    let body = serde_json::json!({
        "topicName": topic_name,
        "labelIds": label_ids,
        "labelFilterBehavior": "INCLUDE",
    });
    let bytes = instrukt_outside::runtime::block_on(async {
        let resp = send_metered(
            client.post(&url).bearer_auth(access_token).json(&body),
            meter,
            &call_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| GmailError::Unavailable("Gmail watch endpoint unreachable".into()))?;
        if !resp.status().is_success() {
            return Err(map_status_error(resp.status(), false));
        }
        read_bounded_body(resp, MAX_JSON_RESPONSE_BYTES)
            .await
            .map_err(|_| GmailError::Unavailable("Gmail watch response exceeded size limit".into()))
    })
    .map_err(|_| GmailError::Unavailable("async runtime unavailable".into()))??;

    #[derive(Deserialize)]
    struct WireWatch {
        #[serde(rename = "historyId")]
        history_id: serde_json::Value,
        expiration: serde_json::Value,
    }
    let parsed: WireWatch = serde_json::from_slice(&bytes)
        .map_err(|_| GmailError::Unavailable("invalid Gmail watch response".into()))?;
    let history_id = json_id_to_string(&parsed.history_id)
        .ok_or_else(|| GmailError::Unavailable("Gmail watch response omitted historyId".into()))?;
    let exp_ms = json_i64(&parsed.expiration)
        .ok_or_else(|| GmailError::Unavailable("Gmail watch response omitted expiration".into()))?;
    let expiration = Timestamp::from_millisecond(exp_ms)
        .map_err(|_| GmailError::Unavailable("invalid Gmail watch expiration timestamp".into()))?;
    Ok(WatchResult {
        history_id,
        expiration,
    })
}

/// Calls `GET /users/me/history` starting from `start_history_id` for
/// `messageAdded` and `labelAdded` events within `label_ids`.
pub fn list_history(
    access_token: &str,
    start_history_id: &str,
    label_ids: &[String],
    meter: &CallMeter,
) -> Result<HistoryDelta, GmailError> {
    let base = api_base()?;
    let client = build_client()?;
    let scope = instrukt_outside::http::origin_scope(&base);
    let call_key = CallKey::new("gmail", scope, "mail_inbox.gmail.history");
    let label_set: BTreeSet<&str> = label_ids.iter().map(String::as_str).collect();
    let single_label = (label_ids.len() == 1).then(|| label_ids[0].as_str());

    let mut seen_ids = BTreeSet::new();
    let mut ordered_ids = Vec::new();
    let mut first_history_id: Option<String> = None;
    let mut page_token: Option<String> = None;

    for _ in 0..MAX_HISTORY_PAGES {
        let mut url = url::Url::parse(&format!("{base}/users/me/history"))
            .map_err(|_| GmailError::Unavailable("invalid Gmail history URL".into()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("startHistoryId", start_history_id);
            pairs.append_pair("historyTypes", "messageAdded");
            pairs.append_pair("historyTypes", "labelAdded");
            if let Some(label) = single_label {
                pairs.append_pair("labelId", label);
            }
            if let Some(ref token) = page_token {
                pairs.append_pair("pageToken", token);
            }
        }
        let url_str: String = url.into();
        let bytes = instrukt_outside::runtime::block_on(async {
            let resp = send_metered(
                client.get(&url_str).bearer_auth(access_token),
                meter,
                &call_key,
                ChargeRule::AllCharged,
            )
            .await
            .map_err(|_| GmailError::Unavailable("Gmail history endpoint unreachable".into()))?;
            if !resp.status().is_success() {
                return Err(map_status_error(resp.status(), true));
            }
            read_bounded_body(resp, MAX_JSON_RESPONSE_BYTES)
                .await
                .map_err(|_| {
                    GmailError::Unavailable("Gmail history response exceeded limit".into())
                })
        })
        .map_err(|_| GmailError::Unavailable("async runtime unavailable".into()))??;

        #[derive(Deserialize)]
        struct WireHistoryResp {
            #[serde(default)]
            history: Vec<WireHistoryEntry>,
            #[serde(rename = "historyId")]
            history_id: Option<serde_json::Value>,
            #[serde(rename = "nextPageToken")]
            next_page_token: Option<String>,
        }
        #[derive(Deserialize)]
        struct WireHistoryEntry {
            #[serde(default, rename = "messagesAdded")]
            messages_added: Vec<WireHistoryMsgWrap>,
            #[serde(default, rename = "labelsAdded")]
            labels_added: Vec<WireHistoryLabelWrap>,
        }
        #[derive(Deserialize)]
        struct WireHistoryMsgWrap {
            message: WireMsgRef,
        }
        #[derive(Deserialize)]
        struct WireHistoryLabelWrap {
            message: WireMsgRef,
            #[serde(default, rename = "labelIds")]
            label_ids: Vec<String>,
        }
        #[derive(Deserialize)]
        struct WireMsgRef {
            id: String,
            #[serde(default, rename = "labelIds")]
            label_ids: Vec<String>,
        }

        let page: WireHistoryResp = serde_json::from_slice(&bytes)
            .map_err(|_| GmailError::Unavailable("invalid Gmail history JSON".into()))?;
        if first_history_id.is_none() {
            first_history_id = page.history_id.as_ref().and_then(json_id_to_string);
        }
        for entry in page.history {
            for added in entry.messages_added {
                let matches_label = added.message.label_ids.is_empty()
                    || added
                        .message
                        .label_ids
                        .iter()
                        .any(|l| label_set.contains(l.as_str()));
                if matches_label
                    && !added.message.id.trim().is_empty()
                    && seen_ids.insert(added.message.id.clone())
                {
                    ordered_ids.push(added.message.id);
                }
            }
            for labeled in entry.labels_added {
                let matches_label = labeled
                    .label_ids
                    .iter()
                    .any(|l| label_set.contains(l.as_str()));
                if matches_label
                    && !labeled.message.id.trim().is_empty()
                    && seen_ids.insert(labeled.message.id.clone())
                {
                    ordered_ids.push(labeled.message.id);
                }
            }
        }
        match page.next_page_token.filter(|t| !t.trim().is_empty()) {
            Some(token) => page_token = Some(token),
            None => break,
        }
    }

    Ok(HistoryDelta {
        message_ids: ordered_ids,
        latest_history_id: first_history_id.unwrap_or_else(|| start_history_id.to_owned()),
    })
}

/// Bounded fallback invoked ONLY when `users.history.list` returns HTTP 404
/// (expired `historyId`): lists recent messages with configured labels after
/// `after_epoch_secs` and returns them together with the current profile `historyId`.
pub fn recover_expired_history(
    access_token: &str,
    after_epoch_secs: i64,
    label_ids: &[String],
    meter: &CallMeter,
) -> Result<HistoryDelta, GmailError> {
    let base = api_base()?;
    let client = build_client()?;
    let scope = instrukt_outside::http::origin_scope(&base);

    // 1. Read current profile historyId first so subsequent changes are not missed.
    let profile_url = format!("{base}/users/me/profile");
    let profile_key = CallKey::new("gmail", scope.clone(), "mail_inbox.gmail.profile");
    let profile_bytes = instrukt_outside::runtime::block_on(async {
        let resp = send_metered(
            client.get(&profile_url).bearer_auth(access_token),
            meter,
            &profile_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| GmailError::Unavailable("Gmail profile endpoint unreachable".into()))?;
        if !resp.status().is_success() {
            return Err(map_status_error(resp.status(), false));
        }
        read_bounded_body(resp, 64 * 1024)
            .await
            .map_err(|_| GmailError::Unavailable("Gmail profile response exceeded limit".into()))
    })
    .map_err(|_| GmailError::Unavailable("async runtime unavailable".into()))??;

    #[derive(Deserialize)]
    struct WireProfile {
        #[serde(rename = "historyId")]
        history_id: serde_json::Value,
    }
    let profile: WireProfile = serde_json::from_slice(&profile_bytes)
        .map_err(|_| GmailError::Unavailable("invalid Gmail profile JSON".into()))?;
    let current_history_id = json_id_to_string(&profile.history_id)
        .ok_or_else(|| GmailError::Unavailable("Gmail profile omitted historyId".into()))?;

    // 2. Bounded recent messages list (max 100) since `after_epoch_secs`.
    let mut url = url::Url::parse(&format!("{base}/users/me/messages"))
        .map_err(|_| GmailError::Unavailable("invalid Gmail messages URL".into()))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("maxResults", "100");
        pairs.append_pair("q", &format!("after:{}", after_epoch_secs.max(0)));
        for label in label_ids {
            pairs.append_pair("labelIds", label);
        }
    }
    let url_str: String = url.into();
    let list_key = CallKey::new("gmail", scope, "mail_inbox.gmail.recovery_list");
    let list_bytes = instrukt_outside::runtime::block_on(async {
        let resp = send_metered(
            client.get(&url_str).bearer_auth(access_token),
            meter,
            &list_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| GmailError::Unavailable("Gmail messages endpoint unreachable".into()))?;
        if !resp.status().is_success() {
            return Err(map_status_error(resp.status(), false));
        }
        read_bounded_body(resp, MAX_JSON_RESPONSE_BYTES)
            .await
            .map_err(|_| {
                GmailError::Unavailable("Gmail messages list response exceeded limit".into())
            })
    })
    .map_err(|_| GmailError::Unavailable("async runtime unavailable".into()))??;

    #[derive(Deserialize)]
    struct WireMsgList {
        #[serde(default)]
        messages: Vec<WireMsgId>,
    }
    #[derive(Deserialize)]
    struct WireMsgId {
        id: String,
    }
    let list: WireMsgList = serde_json::from_slice(&list_bytes)
        .map_err(|_| GmailError::Unavailable("invalid Gmail messages list JSON".into()))?;
    let mut ids = Vec::new();
    let mut seen = BTreeSet::new();
    for msg in list.messages {
        if !msg.id.trim().is_empty() && seen.insert(msg.id.clone()) {
            ids.push(msg.id);
        }
    }
    Ok(HistoryDelta {
        message_ids: ids,
        latest_history_id: current_history_id,
    })
}

/// Calls `GET /users/me/messages/{id}?format=full` and returns only safe
/// structural MIME metadata + decoded plain/HTML body candidates.
pub fn get_message(
    access_token: &str,
    message_id: &str,
    meter: &CallMeter,
) -> Result<ParsedGmailMessage, GmailError> {
    let base = api_base()?;
    let client = build_client()?;
    let scope = instrukt_outside::http::origin_scope(&base);
    let call_key = CallKey::new("gmail", scope, "mail_inbox.gmail.get_message");
    let encoded_id = percent_encoding::utf8_percent_encode(message_id, GMAIL_PATH_SEGMENT_SET);
    let url = format!("{base}/users/me/messages/{encoded_id}?format=full");
    let bytes = instrukt_outside::runtime::block_on(async {
        let resp = send_metered(
            client.get(&url).bearer_auth(access_token),
            meter,
            &call_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| GmailError::Unavailable("Gmail get_message endpoint unreachable".into()))?;
        if !resp.status().is_success() {
            return Err(map_status_error(resp.status(), false));
        }
        read_bounded_body(resp, MAX_JSON_RESPONSE_BYTES)
            .await
            .map_err(|_| GmailError::Unavailable("Gmail message response exceeded limit".into()))
    })
    .map_err(|_| GmailError::Unavailable("async runtime unavailable".into()))??;

    #[derive(Deserialize)]
    struct WireMessage {
        id: String,
        #[serde(default)]
        payload: Option<WirePart>,
    }
    #[derive(Deserialize)]
    struct WirePart {
        #[serde(default, rename = "partId")]
        part_id: String,
        #[serde(default, rename = "mimeType")]
        mime_type: String,
        #[serde(default)]
        body: Option<WirePartBody>,
        #[serde(default)]
        parts: Vec<WirePart>,
    }
    #[derive(Deserialize)]
    struct WirePartBody {
        #[serde(default, rename = "attachmentId")]
        attachment_id: Option<String>,
        #[serde(default)]
        size: u64,
        #[serde(default)]
        data: Option<String>,
    }

    fn walk_part(
        part: &WirePart,
        fallback_path: &str,
        plain_body: &mut Option<String>,
        html_body: &mut Option<String>,
        out_parts: &mut Vec<MessagePartMeta>,
    ) {
        let part_id = if part.part_id.trim().is_empty() {
            fallback_path.to_owned()
        } else {
            part.part_id.trim().to_owned()
        };
        let raw_mime = part.mime_type.trim().to_ascii_lowercase();
        let attachment_id = part
            .body
            .as_ref()
            .and_then(|b| b.attachment_id.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let inline_data = part
            .body
            .as_ref()
            .and_then(|b| b.data.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let size_bytes = part.body.as_ref().map_or(0, |b| b.size);

        if attachment_id.is_none() && part.parts.is_empty() {
            if raw_mime == "text/plain"
                && plain_body.is_none()
                && let Some(ref b64) = inline_data
                && let Ok(decoded) = decode_gmail_base64(b64)
                && let Ok(text) = String::from_utf8(decoded)
            {
                *plain_body = Some(text);
            } else if raw_mime == "text/html"
                && html_body.is_none()
                && let Some(ref b64) = inline_data
                && let Ok(decoded) = decode_gmail_base64(b64)
                && let Ok(text) = String::from_utf8(decoded)
            {
                *html_body = Some(text);
            }
        }

        // Expose attachment parts (and PDF inline parts) using ONLY an
        // allowlisted media type — never raw sender-controlled filenames.
        if attachment_id.is_some() || raw_mime == "application/pdf" {
            let media_type = allowlist_media_type(&raw_mime).to_owned();
            let pdf_eligible =
                media_type == "application/pdf" || media_type == "application/octet-stream";
            out_parts.push(MessagePartMeta {
                part_id,
                media_type,
                size_bytes,
                pdf_eligible,
                attachment_id,
                inline_data,
            });
        }

        for (idx, child) in part.parts.iter().enumerate() {
            let child_path = if fallback_path.is_empty() {
                idx.to_string()
            } else {
                format!("{fallback_path}.{idx}")
            };
            walk_part(child, &child_path, plain_body, html_body, out_parts);
        }
    }

    let wire: WireMessage = serde_json::from_slice(&bytes)
        .map_err(|_| GmailError::Unavailable("invalid Gmail message JSON".into()))?;
    let mut plain_body = None;
    let mut html_body = None;
    let mut parts = Vec::new();
    if let Some(ref root) = wire.payload {
        walk_part(root, "0", &mut plain_body, &mut html_body, &mut parts);
    }
    Ok(ParsedGmailMessage {
        id: wire.id,
        plain_body,
        html_body,
        parts,
    })
}

/// Calls `GET /users/me/messages/{message_id}/attachments/{attachment_id}` and
/// decodes the bounded original binary attachment bytes.
pub fn get_attachment_bytes(
    access_token: &str,
    message_id: &str,
    attachment_id: &str,
    meter: &CallMeter,
) -> Result<Vec<u8>, GmailError> {
    let base = api_base()?;
    let client = build_client()?;
    let scope = instrukt_outside::http::origin_scope(&base);
    let call_key = CallKey::new("gmail", scope, "mail_inbox.gmail.get_attachment");
    let enc_msg = percent_encoding::utf8_percent_encode(message_id, GMAIL_PATH_SEGMENT_SET);
    let enc_att = percent_encoding::utf8_percent_encode(attachment_id, GMAIL_PATH_SEGMENT_SET);
    let url = format!("{base}/users/me/messages/{enc_msg}/attachments/{enc_att}");
    let bytes = instrukt_outside::runtime::block_on(async {
        let resp = send_metered(
            client.get(&url).bearer_auth(access_token),
            meter,
            &call_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| GmailError::Unavailable("Gmail attachment endpoint unreachable".into()))?;
        if !resp.status().is_success() {
            return Err(map_status_error(resp.status(), false));
        }
        read_bounded_body(resp, MAX_ATTACHMENT_RESPONSE_BYTES)
            .await
            .map_err(|_| GmailError::TooLarge)
    })
    .map_err(|_| GmailError::Unavailable("async runtime unavailable".into()))??;

    #[derive(Deserialize)]
    struct WireAttachment {
        data: String,
    }
    let wire: WireAttachment = serde_json::from_slice(&bytes)
        .map_err(|_| GmailError::Unavailable("invalid Gmail attachment JSON".into()))?;
    let decoded = decode_gmail_base64(wire.data.trim())
        .map_err(|_| GmailError::Unavailable("invalid base64 attachment payload".into()))?;
    if decoded.len() > MAX_PDF_BYTES {
        return Err(GmailError::TooLarge);
    }
    Ok(decoded)
}

pub(crate) fn decode_gmail_base64(raw: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&cleaned)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&cleaned))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(&cleaned))
}

fn allowlist_media_type(raw: &str) -> &'static str {
    let base = raw.split(';').next().unwrap_or("").trim();
    match base {
        "application/pdf" => "application/pdf",
        "application/octet-stream" => "application/octet-stream",
        "text/plain" => "text/plain",
        "text/html" => "text/html",
        "text/csv" => "text/csv",
        "application/xml" | "text/xml" => "application/xml",
        "image/png" => "image/png",
        "image/jpeg" => "image/jpeg",
        _ => "other",
    }
}

fn json_id_to_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn json_i64(v: &serde_json::Value) -> Option<i64> {
    match v {
        serde_json::Value::Number(n) => n.as_i64(),
        serde_json::Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}
