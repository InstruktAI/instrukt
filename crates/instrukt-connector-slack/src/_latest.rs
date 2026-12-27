//! Whether an edited message was the latest a person had written in its
//! conversation, from the history the app can already read.
use instrukt_connector::ConnectorError;
use jiff::Timestamp;
use serde_json::Value;

use crate::{
    Me, Slack, SlackError, human_sender, message_ts, slack_failed, slack_timestamp,
    split_conversation, ts_micros, written,
};

/// Pages one listing is read for before the message counts as not established.
const MAX_PAGES: usize = 10;

/// What a listing says about the span from the message to its edit.
#[derive(Debug, PartialEq, Eq)]
enum Span {
    /// Nobody wrote in it. `replied` is whether the message has replies.
    Quiet { replied: bool },
    /// Somebody wrote in it, the message is gone, or the pages ran out.
    Unestablished,
}

pub(crate) async fn latest_when_edited(
    slack: &Slack,
    conversation: &str,
    message: &str,
    edited_at: Timestamp,
) -> Result<bool, ConnectorError> {
    match read(slack, conversation, message, edited_at).await {
        Err(SlackError::Api { method, cause }) => {
            tracing::warn!(target: crate::LOG_TARGET, event = "connector_latest_unestablished", company = %slack.api.company, connector = %slack.api.connector, %method, %cause);
            Ok(false)
        }
        other => other.map_err(slack_failed),
    }
}

async fn read(
    slack: &Slack,
    conversation: &str,
    message: &str,
    edited_at: Timestamp,
) -> Result<bool, SlackError> {
    let Some(written) = ts_micros(message) else {
        return Ok(false);
    };
    let span = (written, edited_at.as_microsecond());
    let me = slack.me().await?;
    let (channel, thread) = split_conversation(conversation);
    let listed = match thread {
        Some(root) if root != message => scan(slack, &me, channel, Some(root), span).await?,
        _ => scan(slack, &me, channel, None, span).await?,
    };
    Ok(match (listed, thread) {
        (Span::Unestablished, _) => false,
        (Span::Quiet { replied: true }, Some(root)) if root == message => {
            scan(slack, &me, channel, Some(root), span).await? != Span::Unestablished
        }
        (Span::Quiet { .. }, _) => true,
    })
}

/// Read one listing of `channel`, the thread under `root` or the top level,
/// from the message to its edit.
async fn scan(
    slack: &Slack,
    me: &Me,
    channel: &str,
    root: Option<&str>,
    (written_at, edited_at): (i64, i64),
) -> Result<Span, SlackError> {
    let method = match root {
        Some(_) => "conversations.replies",
        None => "conversations.history",
    };
    let (oldest, latest) = (slack_timestamp(written_at), slack_timestamp(edited_at));
    let mut cursor = None::<String>;
    let mut replied = None;
    for _ in 0..MAX_PAGES {
        let mut args = vec![
            ("channel", channel),
            ("oldest", oldest.as_str()),
            ("latest", latest.as_str()),
            ("inclusive", "true"),
            ("limit", "200"),
        ];
        if let Some(root) = root {
            args.push(("ts", root));
        }
        if let Some(cursor) = &cursor {
            args.push(("cursor", cursor));
        }
        let body = slack.api.read(method, &args).await?;
        let page = body
            .get("messages")
            .and_then(Value::as_array)
            .ok_or_else(|| SlackError::Api {
                method: method.into(),
                cause: "no messages".into(),
            })?;
        for item in page {
            let Some(at) = message_ts(item) else {
                continue;
            };
            if at == written_at {
                replied = Some(item["reply_count"].as_u64().unwrap_or(0) > 0);
            } else if (written_at..=edited_at).contains(&at)
                && belongs(item, root)
                && written(item)
                && human_sender(item, me).is_some()
            {
                return Ok(Span::Unestablished);
            }
        }
        cursor = body
            .pointer("/response_metadata/next_cursor")
            .and_then(Value::as_str)
            .filter(|cursor| !cursor.is_empty())
            .map(str::to_owned);
        if cursor.is_none() {
            return Ok(match replied {
                Some(replied) if body["has_more"] != true => Span::Quiet { replied },
                _ => Span::Unestablished,
            });
        }
    }
    Ok(Span::Unestablished)
}

/// Whether `item` belongs to the listing's conversation: at the top level, a
/// thread reply also sent to the channel belongs to its thread.
fn belongs(item: &Value, root: Option<&str>) -> bool {
    root.is_some()
        || item["thread_ts"]
            .as_str()
            .is_none_or(|parent| item["ts"].as_str() == Some(parent))
}
