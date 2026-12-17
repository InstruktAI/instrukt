//! Slack history traversal for reconnect watermark read-back
//! (`project/instrukt/spec/feature/company/slack-connector`).
use super::{
    AddressEvidence, Incoming, Me, Slack, SlackError, addressed_sender, ts_micros, ts_time,
};
use instrukt_connector::{ReadBackError, ReadBackPage};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize)]
enum Listing {
    Channels,
    History {
        channel: String,
        direct: bool,
    },
    Replies {
        channel: String,
        direct: bool,
        parent: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Request {
    listing: Listing,
    cursor: String,
}

impl Request {
    fn new(listing: Listing) -> Self {
        Self {
            listing,
            cursor: String::new(),
        }
    }
}

impl Slack {
    pub(super) async fn history_page(
        &self,
        from: Timestamp,
        position: Option<String>,
    ) -> Result<ReadBackPage, ReadBackError> {
        let mut pending: Vec<Request> = match position {
            Some(position) => serde_json::from_str(&position).map_err(failed)?,
            None => vec![Request::new(Listing::Channels)],
        };
        let request = pending
            .pop()
            .ok_or_else(|| failed("empty Slack read-back position"))?;
        let oldest = format!(
            "{}.{:06}",
            from.as_second(),
            from.subsec_nanosecond() / 1000
        );
        let (method, collection, mut form) = match &request.listing {
            Listing::Channels => (
                "users.conversations",
                "channels",
                vec![("types", "public_channel,private_channel,im")],
            ),
            Listing::History { channel, .. } => (
                "conversations.history",
                "messages",
                vec![("channel", channel.as_str())],
            ),
            Listing::Replies {
                channel, parent, ..
            } => (
                "conversations.replies",
                "messages",
                vec![
                    ("channel", channel.as_str()),
                    ("ts", parent.as_str()),
                    ("oldest", oldest.as_str()),
                    ("inclusive", "true"),
                ],
            ),
        };
        form.push(("limit", "200"));
        if !request.cursor.is_empty() {
            form.push(("cursor", &request.cursor));
        }
        let me = self.me().await.map_err(web_error)?;
        let body = match self.api.read(method, &form).await {
            Err(SlackError::Api { cause, .. })
                if !request.cursor.is_empty() && cause == "invalid_cursor" =>
            {
                form.pop();
                self.api.read(method, &form).await
            }
            result => result,
        };
        let body = match body {
            Err(SlackError::Api { cause, .. })
                if method == "conversations.replies" && cause == "thread_not_found" =>
            {
                return Ok(ReadBackPage {
                    items: Vec::new(),
                    next: continuation(&pending)?,
                });
            }
            result => result.map_err(web_error)?,
        };
        let page = body[collection]
            .as_array()
            .ok_or_else(|| failed(format!("{method} omitted {collection}")))?;
        let next = body["response_metadata"]["next_cursor"]
            .as_str()
            .unwrap_or_default();
        if next.is_empty() && body["has_more"] == true {
            return Err(failed(format!("{method} omitted the next cursor")));
        }
        if !next.is_empty()
            && next == request.cursor
            && form.last().is_some_and(|(name, _)| *name == "cursor")
        {
            return Err(failed(format!("{method} repeated its cursor")));
        }
        let mut items = Vec::new();
        let mut children = Vec::new();
        for item in page {
            match &request.listing {
                Listing::Channels => {
                    let id = field(item, "id")?;
                    children.push(Listing::History {
                        channel: id.to_owned(),
                        direct: item["is_im"].as_bool().unwrap_or(false),
                    });
                }
                Listing::History { channel, direct } => {
                    if let Some(message) =
                        recover(&self.api.connector, &me, channel, None, *direct, item, from)?
                    {
                        items.push(message);
                    }
                    let ts = field(item, "ts")?;
                    // Broadcast replies are entries on this page, but do not
                    // supply a separate parent to traverse.
                    if item["thread_ts"]
                        .as_str()
                        .is_some_and(|parent| parent != ts)
                    {
                        continue;
                    }
                    let has_replies = item["reply_count"].as_u64().unwrap_or(0) > 0;
                    if item["latest_reply"]
                        .as_str()
                        .and_then(ts_time)
                        .map_or(has_replies, |latest| latest >= from)
                    {
                        children.push(Listing::Replies {
                            channel: channel.clone(),
                            direct: *direct,
                            parent: ts.to_owned(),
                        });
                    }
                }
                Listing::Replies {
                    channel,
                    parent,
                    direct,
                } => {
                    if item["ts"].as_str() != Some(parent)
                        && let Some(message) = recover(
                            &self.api.connector,
                            &me,
                            channel,
                            Some(parent),
                            *direct,
                            item,
                            from,
                        )?
                    {
                        items.push(message);
                    }
                }
            }
        }
        if !next.is_empty() {
            pending.push(Request {
                cursor: next.to_owned(),
                ..request
            });
        }
        pending.extend(children.into_iter().rev().map(Request::new));
        Ok(ReadBackPage {
            items,
            next: continuation(&pending)?,
        })
    }
}

fn continuation(pending: &[Request]) -> Result<Option<String>, ReadBackError> {
    if pending.is_empty() {
        Ok(None)
    } else {
        serde_json::to_string(pending).map(Some).map_err(failed)
    }
}

fn failed(error: impl std::fmt::Display) -> ReadBackError {
    ReadBackError {
        cause: error.to_string(),
        wait: None,
    }
}

/// A Slack failure of a read, with the outside gate's wait when Slack was
/// unavailable.
fn web_error(error: SlackError) -> ReadBackError {
    match error {
        SlackError::Unavailable {
            method,
            cause,
            wait,
        } => ReadBackError {
            cause: super::unavailable_cause(&method, cause.as_deref()),
            wait: Some(wait),
        },
        other => failed(other),
    }
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str, ReadBackError> {
    value[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| failed(format!("Slack read-back omitted {name}")))
}

fn recover(
    connector: &str,
    me: &Me,
    channel: &str,
    parent: Option<&str>,
    direct: bool,
    message: &Value,
    from: Timestamp,
) -> Result<Option<(Incoming, String)>, ReadBackError> {
    let evidence = if direct {
        AddressEvidence::HistoryDirectMessage
    } else {
        AddressEvidence::HistoryChannelOrThread
    };
    let Some(sender) = addressed_sender(message, me, evidence) else {
        return Ok(None);
    };
    let text = message["text"].as_str().unwrap_or_default();
    let ts = field(message, "ts")?;
    let written_at =
        ts_time(ts).ok_or_else(|| failed("Slack read-back found an invalid message time"))?;
    if written_at < from {
        return Ok(None);
    }
    let timestamp =
        ts_micros(ts).ok_or_else(|| failed("Slack read-back found an invalid message time"))?;
    let thread = message["thread_ts"].as_str().or(parent).unwrap_or(ts);
    Ok(Some((
        Incoming {
            connector: connector.to_owned(),
            conversation: if direct {
                channel.to_owned()
            } else {
                format!("{channel}/{thread}")
            },
            message: ts.to_owned(),
            sender: sender.to_owned(),
            written_at,
            text: text.to_owned(),
            is_direct: direct,
            thread: (!direct).then(|| thread.to_owned()),
            attachments: crate::_files::extract_attachments(message),
            registration: None,
            reply_reference: None,
        },
        format!("https://app.slack.com/archives/{channel}/p{timestamp}"),
    )))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn me() -> Me {
        Me {
            user: "UAGENT".into(),
            bot: Some("BAGENT".into()),
            team: "T1".into(),
        }
    }

    #[test]
    fn channel_not_found_maps_to_visible_read_back_error() {
        let err = web_error(SlackError::Api {
            method: "conversations.history".into(),
            cause: "channel_not_found".into(),
        });
        assert!(err.wait.is_none());
        assert!(!err.cause.is_empty());
    }

    #[test]
    fn recover_canonicalizes_thread_broadcast_to_parent_thread() {
        let from = ts_time("1700000000.000000").unwrap();
        let broadcast = json!({
            "ts": "1700000005.000100",
            "thread_ts": "1700000001.000100",
            "subtype": "thread_broadcast",
            "user": "U1",
            "text": "<@UAGENT> broadcast follow-up"
        });
        let (incoming, _) = recover("slack", &me(), "C1", None, false, &broadcast, from)
            .unwrap()
            .unwrap();
        assert_eq!(incoming.conversation, "C1/1700000001.000100");
        assert_eq!(incoming.thread.as_deref(), Some("1700000001.000100"));
        assert!(!incoming.is_direct);
    }

    #[test]
    fn recover_accepts_file_only_direct_message() {
        let from = ts_time("1700000000.000000").unwrap();
        let file_only_dm = json!({
            "ts": "1700000006.000100",
            "subtype": "file_share",
            "user": "U1",
            "text": ""
        });
        let (dm, _) = recover("slack", &me(), "D1", None, true, &file_only_dm, from)
            .unwrap()
            .unwrap();
        assert_eq!(dm.conversation, "D1");
        assert!(dm.is_direct);
        assert_eq!(dm.thread, None);
    }

    #[test]
    fn recover_rejects_edited_direct_message() {
        let from = ts_time("1700000000.000000").unwrap();
        let record = json!({
            "ts": "1700000007.000100",
            "user": "U1",
            "text": "edited",
            "edited": {"ts": "1700000008.000100"}
        });
        assert!(
            recover("slack", &me(), "D1", None, true, &record, from)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn recover_rejects_edited_channel_mention() {
        let from = ts_time("1700000000.000000").unwrap();
        let record = json!({
            "ts": "1700000007.000200",
            "user": "U1",
            "text": "<@UAGENT> edited",
            "edited": {"ts": "1700000008.000200"}
        });
        assert!(
            recover("slack", &me(), "C1", None, false, &record, from)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn recover_rejects_untagged_channel_message() {
        let from = ts_time("1700000000.000000").unwrap();
        let record = json!({
            "ts": "1700000007.000300",
            "user": "U1",
            "text": "untagged"
        });
        assert!(
            recover("slack", &me(), "C1", None, false, &record, from)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn recover_rejects_bot_direct_message() {
        let from = ts_time("1700000000.000000").unwrap();
        let record = json!({
            "ts": "1700000007.000400",
            "user": "U1",
            "bot_id": "BOT1",
            "text": "bot"
        });
        assert!(
            recover("slack", &me(), "D1", None, true, &record, from)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn recover_rejects_self_direct_message() {
        let from = ts_time("1700000000.000000").unwrap();
        let record = json!({
            "ts": "1700000007.000500",
            "user": "UAGENT",
            "text": "self"
        });
        assert!(
            recover("slack", &me(), "D1", None, true, &record, from)
                .unwrap()
                .is_none()
        );
    }
}
