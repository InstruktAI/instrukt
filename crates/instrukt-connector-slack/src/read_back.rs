//! Slack history traversal for reconnect watermark read-back
//! (`project/instrukt/spec/feature/company/slack-connector`).
use super::_history::mark;
use super::{
    AddressEvidence, Incoming, Me, Slack, SlackError, addressed_sender, ts_micros, ts_time,
};
use instrukt_connector::{PostMark, ReadBackError, ReadBackPage, ThreadListing};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum `conversations.history` API calls (at 200 messages/page = 10,000
/// most recent parent messages, newest first) allowed per channel during a
/// single reconnect read-back pass. Preserves recovery of recent replies to
/// older parent threads (e.g. 100-day-old parents in ordinary channels) while
/// strictly bounding reconnect cost; when a large channel has older history
/// beyond this bound, pagination for that channel stops cleanly with a warning
/// so all recovered items from those pages and all other channels still
/// complete and advance the reconnect watermark.
pub const MAX_HISTORY_PAGES_PER_CHANNEL: usize = 50;

/// How far back a reconnect reads the threads of a channel with one agent to
/// their end: an edited or removed reply shows in no other listing.
const THREADS_COMPARED: SignedDuration = SignedDuration::from_hours(30 * 24);

#[derive(Serialize, Deserialize)]
enum Listing {
    Channels,
    History {
        channel: String,
        direct: bool,
        #[serde(default)]
        pages_fetched: usize,
    },
    Replies {
        channel: String,
        direct: bool,
        parent: String,
        /// The posts listed so far, of a thread that is read to its end for the
        /// agent of its channel; `None` for every other thread.
        #[serde(default)]
        marks: Option<Vec<PostMark>>,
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
        self.history_page_with_cap(from, position, MAX_HISTORY_PAGES_PER_CHANNEL)
            .await
    }

    async fn history_page_with_cap(
        &self,
        from: Timestamp,
        position: Option<String>,
        max_history_pages: usize,
    ) -> Result<ReadBackPage, ReadBackError> {
        let mut pending: Vec<Request> = match position {
            Some(position) => serde_json::from_str(&position).map_err(failed)?,
            None => vec![Request::new(Listing::Channels)],
        };
        let mut request = pending
            .pop()
            .ok_or_else(|| failed("empty Slack read-back position"))?;
        if let Listing::History {
            channel,
            pages_fetched,
            ..
        } = &request.listing
            && *pages_fetched >= max_history_pages
        {
            tracing::warn!(
                target: "instrukt_connector_slack::read_back",
                event = "history_page_cap_reached",
                connector = %self.api.connector,
                channel = %channel,
                max_history_pages,
            );
            return Ok(ReadBackPage {
                threads: Vec::new(),
                items: Vec::new(),
                next: continuation(&pending)?,
            });
        }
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
                channel,
                parent,
                marks,
                ..
            } => {
                let mut form = vec![("channel", channel.as_str()), ("ts", parent.as_str())];
                match marks {
                    // Metadata tells the app's own notices apart.
                    Some(_) => form.push(("include_all_metadata", "true")),
                    None => form.extend([("oldest", oldest.as_str()), ("inclusive", "true")]),
                }
                ("conversations.replies", "messages", form)
            }
        };
        form.push(("limit", "200"));
        if !request.cursor.is_empty() {
            form.push(("cursor", &request.cursor));
        }
        let me = self.me().await.map_err(web_error)?;
        let mut history_calls = 1usize;
        let body = match self.api.read(method, &form).await {
            Err(SlackError::Api { cause, .. })
                if !request.cursor.is_empty() && cause == "invalid_cursor" =>
            {
                if let Listing::History {
                    channel,
                    pages_fetched,
                    ..
                } = &request.listing
                    && pages_fetched.saturating_add(history_calls) >= max_history_pages
                {
                    tracing::warn!(
                        target: "instrukt_connector_slack::read_back",
                        event = "history_page_cap_reached",
                        connector = %self.api.connector,
                        channel = %channel,
                        max_history_pages,
                    );
                    return Ok(ReadBackPage {
                        threads: Vec::new(),
                        items: Vec::new(),
                        next: continuation(&pending)?,
                    });
                }
                history_calls += 1;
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
                    threads: Vec::new(),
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
        let mut listed = Vec::new();
        let mut threads = Vec::new();
        // How far back a channel with one agent is compared with what that
        // agent was given.
        let recent = self.api.endpoint.gate.now() - THREADS_COMPARED;
        for item in page {
            match &request.listing {
                Listing::Channels => {
                    let id = field(item, "id")?;
                    children.push(Listing::History {
                        channel: id.to_owned(),
                        direct: item["is_im"].as_bool().unwrap_or(false),
                        pages_fetched: 0,
                    });
                }
                Listing::History {
                    channel, direct, ..
                } => {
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
                    let whole = self.channel_agents.contains(channel);
                    let since = if whole { from.min(recent) } else { from };
                    if item["latest_reply"]
                        .as_str()
                        .and_then(ts_time)
                        .map_or(has_replies, |latest| latest >= since)
                    {
                        children.push(Listing::Replies {
                            channel: channel.clone(),
                            direct: *direct,
                            parent: ts.to_owned(),
                            marks: whole.then(Vec::new),
                        });
                    }
                }
                Listing::Replies {
                    channel,
                    parent,
                    direct,
                    marks,
                } => {
                    if marks.is_some() {
                        listed.extend(mark(item, &me));
                    }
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
        if let Listing::Replies {
            channel,
            parent,
            marks: Some(marks),
            ..
        } = &mut request.listing
        {
            marks.append(&mut listed);
            if next.is_empty() {
                threads.push(ThreadListing {
                    channel: channel.clone(),
                    thread: parent.clone(),
                    posts: std::mem::take(marks),
                });
            }
        }
        if !next.is_empty() {
            match request.listing {
                Listing::History {
                    channel,
                    direct,
                    pages_fetched,
                } => {
                    let updated_pages = pages_fetched.saturating_add(history_calls);
                    if updated_pages >= max_history_pages {
                        tracing::warn!(
                            target: "instrukt_connector_slack::read_back",
                            event = "history_page_cap_reached",
                            connector = %self.api.connector,
                            channel = %channel,
                            max_history_pages,
                        );
                    } else {
                        pending.push(Request {
                            listing: Listing::History {
                                channel,
                                direct,
                                pages_fetched: updated_pages,
                            },
                            cursor: next.to_owned(),
                        });
                    }
                }
                other => {
                    pending.push(Request {
                        listing: other,
                        cursor: next.to_owned(),
                    });
                }
            }
        }
        pending.extend(children.into_iter().rev().map(Request::new));
        Ok(ReadBackPage {
            threads,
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
    let edit = super::addressing_edit(message).map_err(failed)?;
    if edit.map_or(written_at, |edit| edit.at) < from {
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
            sender_display: None,
            written_at,
            text: text.to_owned(),
            is_direct: direct,
            thread: (!direct).then(|| thread.to_owned()),
            attachments: crate::_files::extract_attachments(message),
            registration: None,
            reply_reference: None,
            edit,
            channel: (!direct).then(|| channel.to_owned()),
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
    fn recover_takes_a_message_written_before_the_window_and_edited_in_it() {
        let from = ts_time("1700000005.000000").unwrap();
        let record = json!({
            "ts": "1700000001.000200",
            "user": "U1",
            "text": "<@UAGENT> edited",
            "edited": {"ts": "1700000008.000000"}
        });
        let (incoming, _) = recover("slack", &me(), "C1", None, false, &record, from)
            .unwrap()
            .unwrap();
        assert_eq!(
            incoming.edit.map(|edit| edit.at),
            ts_time("1700000008.000000")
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

    async fn mock_slack(
        handler: impl Fn(&str, &str) -> Value + Send + Sync + 'static,
    ) -> (Slack, tokio::task::JoinHandle<()>) {
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let method = path
                        .split('?')
                        .next()
                        .unwrap_or(path)
                        .trim_start_matches("/api/");
                    let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
                    let body_str = req.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
                    let payload = if query.is_empty() { body_str } else { query };
                    let json = handler(method, payload);
                    let body = serde_json::to_string(&json).unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        let gate = instrukt_outside::Gate::new(
            Arc::new(jiff::Timestamp::now),
            Arc::new(std::time::Instant::now),
            instrukt_outside::Report::to(|_| {}),
        );
        let url = format!("http://{addr}/api");
        let endpoint = super::super::SlackEndpoint::from_lookup(
            &|name| (name == super::super::API_URL_SETTING).then(|| url.clone()),
            gate,
        )
        .unwrap();
        let api = crate::SlackApi::new(
            "acme",
            "slack",
            &endpoint,
            "xapp-test".into(),
            "xoxb-test".into(),
        )
        .unwrap();
        let slack = Slack {
            api,
            context_messages: 20,
            customer_channels: false,
            channel_agents: Default::default(),
            identities: Arc::new(Mutex::new(HashMap::new())),
            names: Arc::new(Mutex::new(HashMap::new())),
        };
        (slack, server)
    }

    #[tokio::test]
    async fn a_page_of_a_channel_counts_messages_and_not_slacks_own_notices() {
        use instrukt_connector::{ChannelHistory as _, TopLevel};
        let (slack, server) = mock_slack(|method, payload| match method {
            "auth.test" => json!({"ok": true, "user_id": "UAGENT", "bot_id": "BAGENT", "team_id": "T1"}),
            "conversations.history" if payload.contains("cursor=p2") => json!({
                "ok": true,
                "messages": [{"ts": "1700000001.000100", "user": "U1", "text": "roof"}],
                "response_metadata": {"next_cursor": ""}
            }),
            "conversations.history" => json!({
                "ok": true,
                "messages": [
                    {"ts": "1700000003.000100", "user": "U1", "subtype": "channel_join", "text": "joined"},
                    {"ts": "1700000002.000100", "user": "U2", "subtype": "channel_join", "text": "joined"}
                ],
                "response_metadata": {"next_cursor": "p2"}
            }),
            other => panic!("unexpected Slack method {other}"),
        })
        .await;
        let page = TopLevel::Page {
            before: None,
            limit: 2,
        };
        let posts = slack.top_level("C1", page).await.unwrap();
        server.abort();
        let ids: Vec<_> = posts.into_iter().map(|post| post.id).collect();
        assert_eq!(ids, ["1700000001.000100"]);
    }

    #[tokio::test]
    async fn a_thread_of_a_channel_with_one_agent_is_listed_once_and_to_its_end() {
        let now = jiff::Timestamp::now().as_second();
        let id = |seconds_ago: i64| format!("{}.000100", now - seconds_ago);
        let (root, reply, last) = (id(9_000), id(8_000), id(7_000));
        let replies = (root.clone(), reply.clone(), last.clone());
        let listed = root.clone();
        let (mut slack, server) = mock_slack(move |method, payload| match method {
            "auth.test" => json!({"ok": true, "user_id": "UAGENT", "bot_id": "BAGENT", "team_id": "T1"}),
            "users.conversations" => json!({"ok": true, "channels": [{"id": "C1", "is_im": false}], "response_metadata": {"next_cursor": ""}}),
            "conversations.history" => json!({
                "ok": true,
                "messages": [{"ts": listed, "user": "U1", "text": "roof", "reply_count": 2, "latest_reply": replies.2}],
                "response_metadata": {"next_cursor": ""}
            }),
            "conversations.replies" if payload.contains("cursor=p2") => json!({
                "ok": true,
                "messages": [{"ts": replies.2, "thread_ts": replies.0, "user": "U1", "text": "delivered"}],
                "response_metadata": {"next_cursor": ""}
            }),
            "conversations.replies" => json!({
                "ok": true,
                "messages": [
                    {"ts": replies.0, "thread_ts": replies.0, "user": "U1", "text": "roof"},
                    {"ts": replies.1, "thread_ts": replies.0, "user": "U1", "text": "ordered"}
                ],
                "response_metadata": {"next_cursor": "p2"}
            }),
            other => panic!("unexpected Slack method {other}"),
        })
        .await;
        slack.channel_agents = ["C1".to_owned()].into();

        // Everything in the thread was written before the reconnect's window.
        let from = ts_time(&id(60)).unwrap();
        let mut position = None;
        let mut threads = Vec::new();
        loop {
            let page = slack
                .history_page_with_cap(from, position, 2)
                .await
                .unwrap();
            threads.extend(page.threads);
            position = page.next;
            if position.is_none() {
                break;
            }
        }
        server.abort();
        let listed: Vec<(String, Vec<String>)> = threads
            .into_iter()
            .map(|t| (t.thread, t.posts.into_iter().map(|post| post.id).collect()))
            .collect();
        assert_eq!(listed, [(root.clone(), vec![root, reply, last])]);
    }

    #[tokio::test]
    async fn history_page_completes_cleanly_at_exact_page_cap() {
        let from = ts_time("1700000000.000000").unwrap();
        let (slack, server) = mock_slack(|method, payload| match method {
            "auth.test" => json!({"ok": true, "user_id": "UAGENT", "bot_id": "BAGENT", "team_id": "T1"}),
            "users.conversations" => json!({"ok": true, "channels": [{"id": "C1", "is_im": false}], "response_metadata": {"next_cursor": ""}}),
            "conversations.history" if payload.contains("cursor=p2") => json!({
                "ok": true,
                "messages": [{"ts": "1700000001.000100", "user": "U1", "text": "<@UAGENT> page 2"}],
                "response_metadata": {"next_cursor": ""}
            }),
            "conversations.history" => json!({
                "ok": true,
                "messages": [{"ts": "1700000002.000100", "user": "U1", "text": "<@UAGENT> page 1"}],
                "response_metadata": {"next_cursor": "p2"}
            }),
            other => panic!("unexpected Slack method {other}"),
        })
        .await;

        let mut pos = None;
        let mut recovered = Vec::new();
        loop {
            let page = slack.history_page_with_cap(from, pos, 2).await.unwrap();
            recovered.extend(page.items.into_iter().map(|(inc, _)| inc.text));
            match page.next {
                Some(next) => pos = Some(next),
                None => break,
            }
        }
        server.abort();
        assert_eq!(recovered, vec!["<@UAGENT> page 1", "<@UAGENT> page 2"]);
    }

    #[tokio::test]
    async fn history_page_bounds_over_cap_channel_and_completes_other_channels() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let from = ts_time("1700000000.000000").unwrap();
        let c1_hits = Arc::new(AtomicUsize::new(0));
        let c1_counter = Arc::clone(&c1_hits);
        let (slack, server) = mock_slack(move |method, payload| match method {
            "auth.test" => json!({"ok": true, "user_id": "UAGENT", "bot_id": "BAGENT", "team_id": "T1"}),
            "users.conversations" => json!({
                "ok": true,
                "channels": [
                    {"id": "C1", "is_im": false},
                    {"id": "C2", "is_im": false}
                ],
                "response_metadata": {"next_cursor": ""}
            }),
            "conversations.history" if payload.contains("channel=C1") => {
                c1_counter.fetch_add(1, Ordering::SeqCst);
                if payload.contains("cursor=p2") {
                    json!({
                        "ok": true,
                        "messages": [{"ts": "1700000001.000100", "user": "U1", "text": "<@UAGENT> C1 page 2"}],
                        "response_metadata": {"next_cursor": "p3"}
                    })
                } else {
                    json!({
                        "ok": true,
                        "messages": [{"ts": "1700000002.000100", "user": "U1", "text": "<@UAGENT> C1 page 1"}],
                        "response_metadata": {"next_cursor": "p2"}
                    })
                }
            }
            "conversations.history" if payload.contains("channel=C2") => json!({
                "ok": true,
                "messages": [{"ts": "1700000003.000100", "user": "U1", "text": "<@UAGENT> C2 page 1"}],
                "response_metadata": {"next_cursor": ""}
            }),
            other => panic!("unexpected Slack method {other}"),
        })
        .await;

        let mut pos = None;
        let mut recovered = Vec::new();
        loop {
            let page = slack.history_page_with_cap(from, pos, 2).await.unwrap();
            recovered.extend(page.items.into_iter().map(|(inc, _)| inc.text));
            match page.next {
                Some(next) => pos = Some(next),
                None => break,
            }
        }
        server.abort();
        assert_eq!(c1_hits.load(Ordering::SeqCst), 2);
        assert_eq!(
            recovered,
            vec![
                "<@UAGENT> C1 page 1",
                "<@UAGENT> C1 page 2",
                "<@UAGENT> C2 page 1"
            ]
        );
    }

    #[tokio::test]
    async fn history_page_counts_invalid_cursor_fallback_retry_against_cap() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let from = ts_time("1700000000.000000").unwrap();
        let history_hits = Arc::new(AtomicUsize::new(0));
        let hits = Arc::clone(&history_hits);
        let (slack, server) = mock_slack(move |method, payload| match method {
            "auth.test" => json!({"ok": true, "user_id": "UAGENT", "bot_id": "BAGENT", "team_id": "T1"}),
            "users.conversations" => json!({
                "ok": true,
                "channels": [
                    {"id": "C1", "is_im": false},
                    {"id": "C2", "is_im": false}
                ],
                "response_metadata": {"next_cursor": ""}
            }),
            "conversations.history" if payload.contains("channel=C1") => {
                let n = hits.fetch_add(1, Ordering::SeqCst);
                if payload.contains("cursor=bad") {
                    json!({"ok": false, "error": "invalid_cursor"})
                } else if n == 0 {
                    json!({
                        "ok": true,
                        "messages": [{"ts": "1700000002.000100", "user": "U1", "text": "<@UAGENT> first"}],
                        "response_metadata": {"next_cursor": "bad"}
                    })
                } else {
                    json!({
                        "ok": true,
                        "messages": [{"ts": "1700000001.000100", "user": "U1", "text": "<@UAGENT> retried"}],
                        "response_metadata": {"next_cursor": "more"}
                    })
                }
            }
            "conversations.history" if payload.contains("channel=C2") => json!({
                "ok": true,
                "messages": [{"ts": "1700000003.000100", "user": "U1", "text": "<@UAGENT> C2 ok"}],
                "response_metadata": {"next_cursor": ""}
            }),
            other => panic!("unexpected Slack method {other}"),
        })
        .await;

        // With cap=2: C1 page 1 uses 1 call; page 2 hits invalid_cursor (2nd call),
        // stops C1 without issuing a 3rd call, and continues cleanly to C2.
        let p0 = slack.history_page_with_cap(from, None, 2).await.unwrap();
        let p1 = slack
            .history_page_with_cap(from, p0.next.clone(), 2)
            .await
            .unwrap();
        let p2 = slack
            .history_page_with_cap(from, p1.next.clone(), 2)
            .await
            .unwrap();
        assert!(p2.items.is_empty());
        assert_eq!(history_hits.load(Ordering::SeqCst), 2);
        let p3 = slack.history_page_with_cap(from, p2.next, 2).await.unwrap();
        assert_eq!(
            p3.items
                .into_iter()
                .map(|(i, _)| i.text)
                .collect::<Vec<_>>(),
            vec!["<@UAGENT> C2 ok"]
        );
        assert!(p3.next.is_none());

        // With cap=3: starting from the saved p1.next (pages_fetched=1), invalid_cursor
        // (call #2) + fallback retry (call #3) recovers the retried page, stops C1 despite
        // cursor "more", and still leaves C2 pending to complete cleanly.
        let p2_cap3 = slack.history_page_with_cap(from, p1.next, 3).await.unwrap();
        assert_eq!(
            p2_cap3
                .items
                .into_iter()
                .map(|(i, _)| i.text)
                .collect::<Vec<_>>(),
            vec!["<@UAGENT> retried"]
        );
        assert_eq!(history_hits.load(Ordering::SeqCst), 4);
        let p3_cap3 = slack
            .history_page_with_cap(from, p2_cap3.next, 3)
            .await
            .unwrap();
        server.abort();
        assert_eq!(
            p3_cap3
                .items
                .into_iter()
                .map(|(i, _)| i.text)
                .collect::<Vec<_>>(),
            vec!["<@UAGENT> C2 ok"]
        );
        assert!(p3_cap3.next.is_none());
    }
}
