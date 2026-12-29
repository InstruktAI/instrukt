//! A whole Slack channel for the one agent that serves it
//! (`project/instrukt/spec/feature/company/channel-agent`): its posts as Slack
//! lists them now, and the events and reconnect listings that tell of a change
//! no top-level listing shows.
use std::collections::BTreeSet;

use instrukt_connector::{
    CapturedSource, ChannelHistory, ChannelNote, ChannelPost, ConnectorError, Earlier,
    OriginEvidence, PostMark, RemovedPost, TopLevel,
};
use jiff::Timestamp;
use serde_json::Value;

use crate::{
    EDITED, Me, Slack, SlackError, cached_names, decode_post_origin, is_instrukt_private,
    is_voice_transcript, notice, own_message, referenced_users, render_context, slack_failed,
    slack_timestamp, split_conversation, ts_micros, ts_time,
};

/// What Slack leaves in place of a removed message that has replies.
const TOMBSTONE: &str = "tombstone";

fn text_field<'a>(item: &'a Value, name: &str) -> Option<&'a str> {
    item.get(name).and_then(Value::as_str)
}

fn is_tombstone(item: &Value) -> bool {
    text_field(item, "subtype") == Some(TOMBSTONE)
}

fn edited_at(item: &Value) -> Option<Timestamp> {
    item.get(EDITED)
        .and_then(|edited| text_field(edited, "ts"))
        .and_then(ts_time)
}

/// The post the thread of `item` started with: `item` itself at the top level.
fn root_of(item: &Value) -> Option<&str> {
    text_field(item, "thread_ts").or_else(|| text_field(item, "ts"))
}

/// Whether `item` stands at the top level: a thread reply also sent to the
/// channel belongs to its thread.
fn top_level(item: &Value) -> bool {
    text_field(item, "thread_ts").is_none_or(|root| text_field(item, "ts") == Some(root))
}

/// Whether the agent is ever given `item`.
fn given(item: &Value, me: &Me) -> bool {
    !(notice(item)
        || is_instrukt_private(item)
        || (own_message(item, me) && is_voice_transcript(item)))
}

/// One listed post without its text, for a listing that is only compared.
pub(crate) fn mark(item: &Value, me: &Me) -> Option<PostMark> {
    given(item, me).then_some(())?;
    let id = text_field(item, "ts")?;
    Some(PostMark {
        id: id.to_owned(),
        written_at: ts_time(id)?,
        edited_at: edited_at(item),
        removed: is_tombstone(item),
    })
}

/// Whether `author` is the id of a person or app in Slack's records, and not
/// the name an integration posted under.
fn is_user(author: &str) -> bool {
    author.starts_with(['U', 'W'])
        && author
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn post(item: &Value, me: &Me) -> Option<ChannelPost> {
    let mark = mark(item, me)?;
    let own = own_message(item, me);
    Some(ChannelPost {
        author: ["user", "username", "bot_id"]
            .into_iter()
            .find_map(|name| text_field(item, name).filter(|value| !value.is_empty()))
            .unwrap_or_default()
            .to_owned(),
        own,
        origin: if own {
            decode_post_origin(item)
        } else {
            OriginEvidence::Absent
        },
        text: text_field(item, "text").unwrap_or_default().to_owned(),
        files: crate::_files::extract_attachments(item)
            .into_iter()
            .map(|file| file.name)
            .collect(),
        replies: item["reply_count"].as_u64().unwrap_or(0),
        latest_reply: text_field(item, "latest_reply").and_then(ts_time),
        id: mark.id,
        written_at: mark.written_at,
        edited_at: mark.edited_at,
        removed: mark.removed,
    })
}

/// Whether an Events API event is a `message` of a channel, public or private.
pub(crate) fn in_channel(event: &Value) -> bool {
    text_field(event, "type") == Some("message")
        && matches!(text_field(event, "channel_type"), Some("channel" | "group"))
}

/// The removed message `id`, by what Slack still tells of it; `None` for one the
/// agent is never given and for a post of the app's own.
fn removed_post(previous: &Value, id: &str, me: &Me) -> Option<RemovedPost> {
    let author = text_field(previous, "user")
        .filter(|_| given(previous, me) && !own_message(previous, me))?;
    Some(RemovedPost {
        id: id.to_owned(),
        author: author.to_owned(),
        written_at: ts_time(id)?,
    })
}

/// What a `message` event of a channel with one agent tells: that
/// a reply was written, a post edited or a post removed. A new post at the top
/// level needs no word, since the top level is listed at every call. `None` for
/// every other channel and event, such as an added link preview.
pub(crate) fn changed(event: &Value, me: &Me, served: &BTreeSet<String>) -> Option<ChannelNote> {
    let channel = text_field(event, "channel").filter(|channel| served.contains(*channel))?;
    let note = |thread: &str, removed: Option<RemovedPost>| {
        Some(ChannelNote {
            channel: channel.to_owned(),
            thread: thread.to_owned(),
            removed,
        })
    };
    match text_field(event, "subtype") {
        Some("message_deleted") => {
            let previous = event.get("previous_message").unwrap_or(&Value::Null);
            let id = text_field(event, "deleted_ts").or_else(|| text_field(previous, "ts"))?;
            let thread = text_field(previous, "thread_ts").unwrap_or(id);
            note(thread, removed_post(previous, id, me))
        }
        Some("message_changed") => {
            let message = event.get("message")?;
            let thread = root_of(message)?;
            // A removed message that has replies leaves a placeholder.
            if is_tombstone(message) {
                let previous = event.get("previous_message").unwrap_or(&Value::Null);
                return note(
                    thread,
                    removed_post(previous, text_field(message, "ts")?, me),
                );
            }
            message.get(EDITED).is_some().then_some(())?;
            note(thread, None)
        }
        _ => note(text_field(event, "thread_ts")?, None),
    }
}

impl Slack {
    /// Every message `method` lists, page by page, until `enough` says that the
    /// ones so far suffice. A thread Slack no longer has is an empty listing.
    async fn listing(
        &self,
        method: &str,
        args: &[(&str, &str)],
        enough: impl Fn(&[Value]) -> bool,
    ) -> Result<Vec<Value>, SlackError> {
        let mut listed = Vec::new();
        let mut cursor = None::<String>;
        loop {
            let mut args = args.to_vec();
            args.extend([("limit", "200"), ("include_all_metadata", "true")]);
            if let Some(cursor) = &cursor {
                args.push(("cursor", cursor));
            }
            let mut body = match self.api.read(method, &args).await {
                Err(SlackError::Api { cause, .. }) if cause == "thread_not_found" => {
                    return Ok(Vec::new());
                }
                result => result?,
            };
            let unread = |cause: &str| SlackError::Api {
                method: method.to_owned(),
                cause: cause.to_owned(),
            };
            match body.get_mut("messages").map(Value::take) {
                Some(Value::Array(page)) => listed.extend(page),
                _ => return Err(unread("no messages")),
            }
            let next = body
                .pointer("/response_metadata/next_cursor")
                .and_then(Value::as_str)
                .filter(|next| !next.is_empty())
                .map(str::to_owned);
            if next.is_none() && body["has_more"] == true && !enough(&listed) {
                return Err(unread("more messages without a cursor"));
            }
            if next.is_none() || enough(&listed) {
                return Ok(listed);
            }
            if next == cursor {
                return Err(unread("the listing repeated its cursor"));
            }
            cursor = next;
        }
    }
}

#[async_trait::async_trait]
impl ChannelHistory for Slack {
    fn limit(&self) -> usize {
        usize::try_from(self.context_messages).unwrap_or(usize::MAX)
    }

    fn channel_of<'a>(&self, conversation: &'a str) -> &'a str {
        split_conversation(conversation).0
    }

    fn thread_conversation(&self, channel: &str, root: &str) -> String {
        format!("{channel}/{root}")
    }

    async fn top_level(
        &self,
        channel: &str,
        which: TopLevel<'_>,
    ) -> Result<Vec<ChannelPost>, ConnectorError> {
        let me = self.me().await.map_err(slack_failed)?;
        let mut args = vec![("channel", channel)];
        let oldest;
        let mut wanted = usize::MAX;
        match which {
            TopLevel::Since(since) => {
                oldest = slack_timestamp(since.as_microsecond());
                args.push(("oldest", oldest.as_str()));
            }
            TopLevel::Page { before, limit } => {
                wanted = limit;
                if let Some(before) = before {
                    ts_micros(before).ok_or_else(|| {
                        ConnectorError::new(format!("`{before}` is no message id of Slack"))
                    })?;
                    args.push(("latest", before));
                }
            }
        }
        let kept = |item: &Value| top_level(item) && given(item, &me);
        let listed = self
            .listing("conversations.history", &args, |listed| {
                wanted < usize::MAX && listed.iter().filter(|item| kept(item)).count() >= wanted
            })
            .await
            .map_err(slack_failed)?;
        let mut posts: Vec<ChannelPost> = listed
            .iter()
            .filter(|item| kept(item))
            .filter_map(|item| post(item, &me))
            .collect();
        posts.sort_by_key(|post| std::cmp::Reverse(post.written_at));
        posts.dedup_by(|a, b| a.id == b.id);
        posts.truncate(wanted);
        Ok(posts)
    }

    async fn thread(&self, channel: &str, root: &str) -> Result<Vec<ChannelPost>, ConnectorError> {
        let me = self.me().await.map_err(slack_failed)?;
        let listed = self
            .listing(
                "conversations.replies",
                &[("channel", channel), ("ts", root)],
                |_| false,
            )
            .await
            .map_err(slack_failed)?;
        let mut posts: Vec<ChannelPost> =
            listed.iter().filter_map(|item| post(item, &me)).collect();
        posts.sort_by_key(|post| post.written_at);
        posts.dedup_by(|a, b| a.id == b.id);
        Ok(posts)
    }

    async fn addressed(
        &self,
        conversation: &str,
        text: &str,
    ) -> Result<CapturedSource, ConnectorError> {
        let me = self.me().await.map_err(slack_failed)?;
        Ok(self.captured(conversation, text, &[], &me).await)
    }

    async fn described(&self, posts: &[ChannelPost]) -> Vec<Earlier> {
        let records: Vec<Value> = posts
            .iter()
            .map(|post| {
                let author = if is_user(&post.author) {
                    "user"
                } else {
                    "username"
                };
                serde_json::json!({"ts": post.id, author: post.author, "text": post.text})
            })
            .collect();
        let mut names = self.names();
        for user in referenced_users("", &records) {
            let _ = names.of(user).await;
        }
        let nobody = Me {
            user: String::new(),
            bot: None,
            team: String::new(),
        };
        let mut described = cached_names(&self.names, |lookup| {
            render_context("", &records, &nobody, lookup)
        })
        .selected_newest_first;
        for (earlier, post) in described.iter_mut().zip(posts) {
            earlier.own = post.own;
            if post.own {
                earlier.email = None;
            }
        }
        described
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::{Value, json};

    use super::{ChannelNote, RemovedPost, changed, ts_time};
    use crate::Me;

    fn told(event: Value) -> Option<ChannelNote> {
        let me = Me {
            user: "UAGENT".into(),
            bot: Some("BAGENT".into()),
            team: "T1".into(),
        };
        changed(&event, &me, &BTreeSet::from(["C1".to_owned()]))
    }

    fn note(thread: &str, removed: Option<RemovedPost>) -> Option<ChannelNote> {
        Some(ChannelNote {
            channel: "C1".into(),
            thread: thread.into(),
            removed,
        })
    }

    #[test]
    fn a_reply_names_its_thread_and_a_top_level_message_or_another_channel_nothing() {
        let reply = json!({"channel": "C1", "user": "U1", "ts": "2.0", "thread_ts": "1.0"});
        assert_eq!(told(reply.clone()), note("1.0", None));
        let mut elsewhere = reply;
        elsewhere["channel"] = json!("C2");
        assert_eq!(told(elsewhere), None);
        assert_eq!(
            told(json!({"channel": "C1", "user": "U1", "ts": "2.0"})),
            None
        );
    }

    #[test]
    fn an_edited_reply_names_its_thread_and_an_added_preview_nothing() {
        let preview = json!({
            "channel": "C1", "subtype": "message_changed",
            "message": {"user": "U1", "ts": "2.0", "thread_ts": "1.0"}
        });
        assert_eq!(told(preview.clone()), None);
        let mut edited = preview;
        edited["message"]["edited"] = json!({"user": "U1", "ts": "3.0"});
        assert_eq!(told(edited), note("1.0", None));
    }

    #[test]
    fn a_removed_message_that_has_replies_is_named_as_every_other() {
        let placeholder = json!({
            "channel": "C1", "subtype": "message_changed",
            "message": {"subtype": "tombstone", "user": "USLACKBOT", "ts": "2.000100", "thread_ts": "2.000100"},
            "previous_message": {"user": "U1", "ts": "2.000100", "thread_ts": "2.000100"}
        });
        assert_eq!(
            told(placeholder),
            note(
                "2.000100",
                Some(RemovedPost {
                    id: "2.000100".into(),
                    author: "U1".into(),
                    written_at: ts_time("2.000100").unwrap(),
                })
            )
        );
    }

    #[test]
    fn a_removed_message_is_named_with_its_writer_and_time() {
        let removed = json!({
            "channel": "C1", "subtype": "message_deleted", "deleted_ts": "2.000100",
            "previous_message": {"user": "U1", "ts": "2.000100", "thread_ts": "1.0"}
        });
        assert_eq!(
            told(removed),
            note(
                "1.0",
                Some(RemovedPost {
                    id: "2.000100".into(),
                    author: "U1".into(),
                    written_at: ts_time("2.000100").unwrap(),
                })
            )
        );
    }
}
