//! Native Slack scheduled chat messages (`chat.scheduleMessage`,
//! `chat.scheduledMessages.list`, `chat.deleteScheduledMessage`) under the
//! existing `chat:write` and `im:read` bot scopes (`project/instrukt/spec/feature/company/slack-connector`).
//!
//! Invariants:
//! - Never attaches Slack `metadata` to `chat.scheduleMessage` (Slack's official
//!   documentation notes scheduled messages carrying `metadata` will not post).
//! - Uses `markdown_text` alone (mutually exclusive with `text` and `blocks`).
//! - Never calls `conversations.open` (`im:write` is not requested): scheduling
//!   to an email target passes the verified user ID (`U...`) directly to
//!   `chat.scheduleMessage`, and filtering `chat.scheduledMessages.list` by
//!   email locates any existing DM channel ID via bounded
//!   `users.conversations(types=im)` under `im:read`.
//! - Every paginated Slack read is hard-bounded by [`MAX_SCHEDULED_PAGES`].
use instrukt_connector::{
    ConnectorError, ResolvedTarget, ScheduledMessage, ScheduledReceipt, TargetKind,
};
use jiff::Timestamp;
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Slack, SlackError, slack_failed, split_conversation};

/// Hard cap on Slack pagination pages when listing scheduled messages or
/// locating an existing DM channel for an email filter.
const MAX_SCHEDULED_PAGES: usize = 25;

#[derive(Serialize)]
struct ScheduleMessageRequest<'a> {
    channel: &'a str,
    markdown_text: &'a str,
    post_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_ts: Option<&'a str>,
}

#[derive(Deserialize)]
struct ScheduleMessageResponse {
    channel: String,
    #[serde(deserialize_with = "deserialize_string_or_int")]
    scheduled_message_id: String,
    #[serde(deserialize_with = "deserialize_unix_seconds")]
    post_at: i64,
}

#[derive(Serialize)]
struct ListScheduledMessagesRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    channel: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<&'a str>,
    limit: u16,
}

#[derive(Deserialize)]
struct ListScheduledMessagesResponse {
    #[serde(default)]
    scheduled_messages: Vec<SlackScheduledEntry>,
    response_metadata: Option<ResponseMetadata>,
}

#[derive(Deserialize)]
struct ResponseMetadata {
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct SlackScheduledEntry {
    #[serde(deserialize_with = "deserialize_string_or_int")]
    id: String,
    channel_id: String,
    #[serde(deserialize_with = "deserialize_unix_seconds")]
    post_at: i64,
    #[serde(default, deserialize_with = "deserialize_opt_unix_seconds")]
    date_created: Option<i64>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Serialize)]
struct DeleteScheduledMessageRequest<'a> {
    channel: &'a str,
    scheduled_message_id: &'a str,
}

/// `ok` is required: the client library passes on an empty body, and an
/// `ok: false` that names no error, as a decoded answer.
#[derive(Deserialize)]
struct DeleteScheduledMessageResponse {
    ok: bool,
}

pub(crate) async fn schedule_message(
    slack: &Slack,
    conversation: &str,
    markdown: &str,
    post_at: Timestamp,
) -> Result<ScheduledReceipt, ConnectorError> {
    let (channel, thread) = split_conversation(conversation);
    let request = ScheduleMessageRequest {
        channel,
        markdown_text: markdown,
        post_at: post_at.as_second(),
        thread_ts: thread,
    };
    let response: ScheduleMessageResponse = slack
        .api
        .post_json("chat.scheduleMessage", &request)
        .await
        .map_err(map_schedule_error)?;
    let scheduled_at = Timestamp::from_second(response.post_at).map_err(|err| {
        ConnectorError::new(format!(
            "Slack chat.scheduleMessage returned invalid post_at {}: {err}",
            response.post_at
        ))
    })?;
    Ok(ScheduledReceipt {
        id: response.scheduled_message_id,
        conversation: response.channel,
        post_at: scheduled_at,
    })
}

pub(crate) async fn list_scheduled_messages(
    slack: &Slack,
    target: Option<&ResolvedTarget>,
) -> Result<Vec<ScheduledMessage>, ConnectorError> {
    let filter_channel = match target {
        None => None,
        Some(resolved) => match &resolved.kind {
            TargetKind::Channel => Some(split_conversation(&resolved.conversation).0.to_owned()),
            TargetKind::Direct { recipient } => {
                let (channel, _) = split_conversation(&resolved.conversation);
                if channel != recipient {
                    Some(channel.to_owned())
                } else {
                    match find_im_channel_for_user(slack, recipient).await? {
                        Some(dm_channel) => Some(dm_channel),
                        None => return Ok(Vec::new()),
                    }
                }
            }
        },
    };
    let mut entries = list_pages(slack, filter_channel.as_deref()).await?;
    entries.sort_by(|a, b| (a.post_at, a.id.as_str()).cmp(&(b.post_at, b.id.as_str())));
    Ok(entries)
}

pub(crate) async fn cancel_scheduled_message(
    slack: &Slack,
    id: &str,
    conversation: Option<&str>,
) -> Result<String, ConnectorError> {
    let channel = match conversation {
        Some(raw) => split_conversation(raw).0.to_owned(),
        None => find_channel_for_scheduled_id(slack, id).await?,
    };
    let request = DeleteScheduledMessageRequest {
        channel: &channel,
        scheduled_message_id: id,
    };
    let response: DeleteScheduledMessageResponse = slack
        .api
        .post_json("chat.deleteScheduledMessage", &request)
        .await
        .map_err(map_cancel_error)?;
    if !response.ok {
        return Err(ConnectorError::new(
            "Slack chat.deleteScheduledMessage did not confirm cancellation",
        ));
    }
    Ok(channel)
}

async fn list_pages(
    slack: &Slack,
    channel: Option<&str>,
) -> Result<Vec<ScheduledMessage>, ConnectorError> {
    let mut items = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_SCHEDULED_PAGES {
        let request = ListScheduledMessagesRequest {
            channel,
            cursor: cursor.as_deref(),
            limit: 200,
        };
        let response: ListScheduledMessagesResponse = slack
            .api
            .post_json("chat.scheduledMessages.list", &request)
            .await
            .map_err(slack_failed)?;
        for entry in response.scheduled_messages {
            let post_at = Timestamp::from_second(entry.post_at).map_err(|err| {
                ConnectorError::new(format!(
                    "Slack chat.scheduledMessages.list returned invalid post_at {}: {err}",
                    entry.post_at
                ))
            })?;
            let created_at = entry
                .date_created
                .and_then(|sec| Timestamp::from_second(sec).ok());
            items.push(ScheduledMessage {
                id: entry.id,
                conversation: entry.channel_id,
                post_at,
                created_at,
                text: entry.text,
            });
        }
        cursor = response
            .response_metadata
            .and_then(|meta| meta.next_cursor)
            .filter(|next| !next.is_empty());
        if cursor.is_none() {
            return Ok(items);
        }
    }
    Err(ConnectorError::new(format!(
        "Slack lists more scheduled messages than the {MAX_SCHEDULED_PAGES} pages read"
    )))
}

async fn find_channel_for_scheduled_id(slack: &Slack, id: &str) -> Result<String, ConnectorError> {
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_SCHEDULED_PAGES {
        let request = ListScheduledMessagesRequest {
            channel: None,
            cursor: cursor.as_deref(),
            limit: 200,
        };
        let response: ListScheduledMessagesResponse = slack
            .api
            .post_json("chat.scheduledMessages.list", &request)
            .await
            .map_err(slack_failed)?;
        if let Some(found) = response
            .scheduled_messages
            .into_iter()
            .find(|entry| entry.id == id)
        {
            return Ok(found.channel_id);
        }
        cursor = response
            .response_metadata
            .and_then(|meta| meta.next_cursor)
            .filter(|next| !next.is_empty());
        if cursor.is_none() {
            break;
        }
    }
    Err(ConnectorError::new(format!(
        "scheduled message `{id}` was not found among pending scheduled messages"
    )))
}

pub(crate) async fn find_im_channel_for_user(
    slack: &Slack,
    user_id: &str,
) -> Result<Option<String>, ConnectorError> {
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_SCHEDULED_PAGES {
        let mut args = vec![("types", "im"), ("limit", "200")];
        if let Some(ref c) = cursor {
            args.push(("cursor", c.as_str()));
        }
        let body = slack
            .api
            .read("users.conversations", &args)
            .await
            .map_err(slack_failed)?;
        if let Some(list) = body.get("channels").and_then(Value::as_array) {
            for channel in list {
                if channel.get("user").and_then(Value::as_str) == Some(user_id)
                    && let Some(id) = channel
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                {
                    return Ok(Some(id.to_owned()));
                }
            }
        }
        cursor = body
            .pointer("/response_metadata/next_cursor")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        if cursor.is_none() {
            return Ok(None);
        }
    }
    Err(ConnectorError::new(format!(
        "Slack lists more direct-message channels than the {MAX_SCHEDULED_PAGES} pages read"
    )))
}

fn map_schedule_error(error: SlackError) -> ConnectorError {
    match &error {
        SlackError::Api { method, cause } if cause == "time_too_far" => ConnectorError::new(
            format!("Slack {method}: time_too_far (exceeds Slack's 120-day scheduling limit)"),
        ),
        _ => slack_failed(error),
    }
}

fn map_cancel_error(error: SlackError) -> ConnectorError {
    match &error {
        SlackError::Api { method, cause } if cause == "invalid_scheduled_message_id" => {
            ConnectorError::new(format!(
                "Slack {method}: invalid_scheduled_message_id (not found, already sent or cancelled, or within Slack's 60-second pre-delivery window)"
            ))
        }
        _ => slack_failed(error),
    }
}

fn deserialize_string_or_int<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::String(s) => Ok(s),
        Value::Number(n) => Ok(n.to_string()),
        other => Err(de::Error::custom(format!(
            "expected string or integer, got {other}"
        ))),
    }
}

fn deserialize_unix_seconds<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    parse_unix_seconds_value(&value).ok_or_else(|| {
        de::Error::custom(format!(
            "expected unix seconds integer or string, got {value}"
        ))
    })
}

fn deserialize_opt_unix_seconds<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_unix_seconds_value(&v)
            .map(Some)
            .ok_or_else(|| de::Error::custom(format!("expected unix seconds, got {v}"))),
    }
}

fn parse_unix_seconds_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_message_response_parses_string_and_integer_post_at() {
        let from_str: ScheduleMessageResponse = serde_json::from_value(serde_json::json!({
            "channel": "D123",
            "scheduled_message_id": "Q1298393284",
            "post_at": "1562180400"
        }))
        .expect("string post_at");
        assert_eq!(from_str.channel, "D123");
        assert_eq!(from_str.scheduled_message_id, "Q1298393284");
        assert_eq!(from_str.post_at, 1562180400);

        let from_int: ScheduleMessageResponse = serde_json::from_value(serde_json::json!({
            "channel": "C123",
            "scheduled_message_id": 1298393284,
            "post_at": 1562180400
        }))
        .expect("int post_at");
        assert_eq!(from_int.scheduled_message_id, "1298393284");
        assert_eq!(from_int.post_at, 1562180400);
    }

    #[test]
    fn list_scheduled_messages_response_preserves_text_and_numeric_ids() {
        let parsed: ListScheduledMessagesResponse = serde_json::from_value(serde_json::json!({
            "scheduled_messages": [
                {
                    "id": 1298393284,
                    "channel_id": "C1H9RESGL",
                    "post_at": 1551991428,
                    "date_created": 1551891734,
                    "text": "Submit timesheets"
                }
            ],
            "response_metadata": { "next_cursor": "" }
        }))
        .expect("valid list response");
        assert_eq!(parsed.scheduled_messages.len(), 1);
        assert_eq!(parsed.scheduled_messages[0].id, "1298393284");
        assert_eq!(parsed.scheduled_messages[0].channel_id, "C1H9RESGL");
        assert_eq!(parsed.scheduled_messages[0].post_at, 1551991428);
        assert_eq!(parsed.scheduled_messages[0].date_created, Some(1551891734));
        assert_eq!(
            parsed.scheduled_messages[0].text.as_deref(),
            Some("Submit timesheets")
        );
    }

    #[test]
    fn schedule_message_request_serializes_without_metadata_or_text_conflict() {
        let req = ScheduleMessageRequest {
            channel: "U123",
            markdown_text: "**Reminder**",
            post_at: 1766221200,
            thread_ts: Some("1700000000.000100"),
        };
        let encoded = serde_json::to_value(&req).expect("serialize request");
        assert_eq!(
            encoded,
            serde_json::json!({
                "channel": "U123",
                "markdown_text": "**Reminder**",
                "post_at": 1766221200,
                "thread_ts": "1700000000.000100"
            })
        );
    }
}
