//! Provider-side member listing, channel listing, and target resolution for
//! Slack (`project/instrukt/spec/feature/company/slack-connector`, Reachable
//! members, channels, and direct outreach).
//!
//! Invariants:
//! - Runs strictly under existing bot scopes (`users:read`, `users:read.email`,
//!   `channels:read`, `groups:read`, `im:read`, `chat:write`). Email targets
//!   resolve to a verified Slack user ID (`U...`) so `SlackApi::answer` posts
//!   via `chat.postMessage(channel: user_id)` without calling `conversations.open`
//!   or requiring `im:write`.
//! - Every user returned by `users.list`, `users.lookupByEmail`, or `users.info`
//!   (including `is_im` DM partners) is gated by `admission(&record, &me)` so
//!   deactivated users, bots, `USLACKBOT`, guests, and external users are never
//!   listed or admitted.
//! - Every paginated Slack read is hard-bounded by [`MAX_TARGET_PAGES`].
use std::collections::BTreeMap;

use instrukt_connector::{
    ConnectorError, ReachableChannel, ReachableMember, ResolvedTarget, TargetError, TargetKind,
    TargetSpec,
};
use serde_json::Value;

use crate::_scheduled::find_im_channel_for_user;
use crate::{Slack, SlackError, admission, notice, slack_failed, split_conversation, ts_micros};

/// Hard cap on Slack pagination pages per member/channel list or channel lookup scan.
const MAX_TARGET_PAGES: usize = 25;

/// Hand every entry Slack lists under `field` of `method` to `visit`, page by
/// page, until it answers `true`. Whether the listing was read to its end or to
/// where `visit` stopped it; `false` when [`MAX_TARGET_PAGES`] cut it off.
pub(crate) async fn scan(
    slack: &Slack,
    method: &str,
    args: &[(&str, &str)],
    field: &str,
    mut visit: impl FnMut(&Value) -> bool,
) -> Result<bool, SlackError> {
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_TARGET_PAGES {
        let mut args = args.to_vec();
        args.push(("limit", "200"));
        if let Some(ref c) = cursor {
            args.push(("cursor", c.as_str()));
        }
        let body = slack.api.read(method, &args).await?;
        let entries = body.get(field).and_then(Value::as_array);
        if entries.into_iter().flatten().any(&mut visit) {
            return Ok(true);
        }
        cursor = next_cursor(&body);
        if cursor.is_none() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) async fn list_members(slack: &Slack) -> Result<Vec<ReachableMember>, ConnectorError> {
    let me = slack.me().await.map_err(slack_failed)?;
    let mut members_by_id: BTreeMap<String, ReachableMember> = BTreeMap::new();
    let complete = scan(slack, "users.list", &[], "members", |record| {
        if let Some(admitted) = admission(record, &me)
            && let Some(id) = record
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        {
            members_by_id.insert(
                id.to_owned(),
                ReachableMember {
                    id: id.to_owned(),
                    name: admitted.name,
                    email: admitted.email,
                    is_admin: admitted.is_admin,
                },
            );
        }
        false
    })
    .await
    .map_err(slack_failed)?;
    if !complete {
        return Err(ConnectorError::new(format!(
            "Slack lists more members than the {MAX_TARGET_PAGES} pages read"
        )));
    }
    let mut members: Vec<ReachableMember> = members_by_id.into_values().collect();
    members.sort_by(|a, b| {
        (
            a.email.is_none(),
            a.email.as_deref().unwrap_or(""),
            a.name.as_str(),
            a.id.as_str(),
        )
            .cmp(&(
                b.email.is_none(),
                b.email.as_deref().unwrap_or(""),
                b.name.as_str(),
                b.id.as_str(),
            ))
    });
    Ok(members)
}

pub(crate) async fn list_channels(slack: &Slack) -> Result<Vec<ReachableChannel>, ConnectorError> {
    list_joined_channels(slack).await
}

pub(crate) async fn resolve_target(
    slack: &Slack,
    spec: &TargetSpec,
) -> Result<ResolvedTarget, TargetError> {
    match spec {
        TargetSpec::Email(email) => resolve_email(slack, email).await,
        TargetSpec::Channel(name) => resolve_channel(slack, name).await,
        TargetSpec::Conversation(raw) => resolve_conversation(slack, raw).await,
    }
}

/// Confirm that an existing Slack reply destination still stands for an
/// unattended or cross-conversation reply, verifying both channel/DM standing
/// and — when a thread timestamp is present — that the thread root still exists
/// and has not been tombstoned.
pub(crate) async fn confirm_reply_destination(
    slack: &Slack,
    conversation: &str,
) -> Result<(), TargetError> {
    let resolved = resolve_conversation(slack, conversation).await?;
    if resolved.conversation != conversation {
        return Err(TargetError::NotFound(format!(
            "conversation `{conversation}` no longer matches its verified destination"
        )));
    }
    let (channel, thread) = parse_raw_conversation(conversation)?;
    let Some(root_ts) = thread else {
        return Ok(());
    };
    let body = match slack
        .api
        .read(
            "conversations.replies",
            &[("channel", channel), ("ts", root_ts), ("limit", "1")],
        )
        .await
    {
        Ok(body) => body,
        Err(SlackError::Api { cause, .. })
            if cause == "thread_not_found" || cause == "channel_not_found" =>
        {
            return Err(TargetError::NotFound(format!(
                "thread `{conversation}` no longer exists or is closed to this app"
            )));
        }
        Err(error) => return Err(TargetError::Provider(slack_failed(error))),
    };
    let root = body
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| {
            messages
                .iter()
                .find(|msg| msg.get("ts").and_then(Value::as_str) == Some(root_ts))
        });
    let Some(root) = root else {
        return Err(TargetError::NotFound(format!(
            "thread `{conversation}` no longer exists or is closed to this app"
        )));
    };
    if root.get("subtype").and_then(Value::as_str) == Some("tombstone") {
        return Err(TargetError::NotFound(format!(
            "thread `{conversation}` root message was deleted"
        )));
    }
    Ok(())
}

/// Whether the direct-message channel with `user_id` holds any message besides
/// Slack's own notices. Reads one page: a page that is not the last one already
/// shows that people have been writing there.
pub(crate) async fn direct_conversation_begun(
    slack: &Slack,
    user_id: &str,
) -> Result<bool, ConnectorError> {
    let Some(channel) = find_im_channel_for_user(slack, user_id).await? else {
        return Ok(false);
    };
    let body = slack
        .api
        .read(
            "conversations.history",
            &[("channel", channel.as_str()), ("limit", "200")],
        )
        .await
        .map_err(slack_failed)?;
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| ConnectorError::new("Slack returned a history without messages"))?;
    Ok(next_cursor(&body).is_some() || messages.iter().any(|message| !notice(message)))
}

async fn resolve_email(slack: &Slack, raw_email: &str) -> Result<ResolvedTarget, TargetError> {
    let normalized = raw_email.trim().to_lowercase();
    let me = slack.me().await.map_err(slack_failed)?;
    let body = match slack
        .api
        .read("users.lookupByEmail", &[("email", normalized.as_str())])
        .await
    {
        Ok(body) => body,
        Err(SlackError::Api { cause, .. }) if cause == "users_not_found" => {
            return Err(TargetError::NotFound(format!(
                "no workspace member found for email `{normalized}`"
            )));
        }
        Err(error) => return Err(TargetError::Provider(slack_failed(error))),
    };
    let Some(record) = body.get("user") else {
        return Err(TargetError::NotFound(format!(
            "no workspace member found for email `{normalized}`"
        )));
    };
    let Some(admitted) = admission(record, &me) else {
        return Err(TargetError::NotFound(format!(
            "`{normalized}` is not an active full member of this workspace"
        )));
    };
    let Some(user_id) = record
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    else {
        return Err(TargetError::NotFound(format!(
            "workspace member record for `{normalized}` has no user id"
        )));
    };
    let display = admitted.email.unwrap_or(normalized);
    Ok(ResolvedTarget {
        conversation: user_id.to_owned(),
        display,
        kind: TargetKind::Direct {
            recipient: user_id.to_owned(),
        },
        reply_reference: None,
    })
}

async fn resolve_channel(slack: &Slack, name: &str) -> Result<ResolvedTarget, TargetError> {
    let channels = list_joined_channels(slack).await?;
    let Some(found) = channels
        .into_iter()
        .find(|channel| channel.name.eq_ignore_ascii_case(name))
    else {
        return Err(TargetError::NotFound(format!(
            "channel `#{name}` was not found or the connector is not a member of it"
        )));
    };
    Ok(ResolvedTarget {
        conversation: found.id,
        display: found.address,
        kind: TargetKind::Channel,
        reply_reference: None,
    })
}

async fn resolve_conversation(slack: &Slack, raw: &str) -> Result<ResolvedTarget, TargetError> {
    let (channel, _thread) = parse_raw_conversation(raw)?;
    let body = match slack
        .api
        .read("conversations.info", &[("channel", channel)])
        .await
    {
        Ok(body) => body,
        Err(SlackError::Api { cause, .. }) if cause == "channel_not_found" => {
            return Err(TargetError::NotFound(format!(
                "conversation `{raw}` was not found"
            )));
        }
        Err(error) => return Err(TargetError::Provider(slack_failed(error))),
    };
    let Some(info) = body.get("channel") else {
        return Err(TargetError::NotFound(format!(
            "conversation `{raw}` was not found"
        )));
    };
    if info.get("is_archived").and_then(Value::as_bool) == Some(true) {
        return Err(TargetError::NotFound(format!(
            "conversation `{raw}` is archived"
        )));
    }
    if info.get("is_im").and_then(Value::as_bool) == Some(true) {
        let Some(user_id) = info
            .get("user")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            return Err(TargetError::NotFound(format!(
                "direct-message conversation `{raw}` has no member user"
            )));
        };
        let me = slack.me().await.map_err(slack_failed)?;
        let record = match slack.api.user(user_id).await {
            Ok(record) => record,
            Err(SlackError::Api { cause, .. })
                if cause == "user_not_found" || cause == "user_not_visible" =>
            {
                return Err(TargetError::NotFound(format!(
                    "direct-message target `{raw}` is not an active full member of this workspace"
                )));
            }
            Err(error) => return Err(TargetError::Provider(slack_failed(error))),
        };
        let Some(admitted) = admission(&record, &me) else {
            return Err(TargetError::NotFound(format!(
                "direct-message target `{raw}` is not an active full member of this workspace"
            )));
        };
        let display = admitted.email.unwrap_or(admitted.name);
        return Ok(ResolvedTarget {
            conversation: raw.to_owned(),
            display,
            kind: TargetKind::Direct {
                recipient: user_id.to_owned(),
            },
            reply_reference: None,
        });
    }
    if info.get("is_member").and_then(Value::as_bool) != Some(true) {
        return Err(TargetError::NotFound(format!(
            "connector is not a member of conversation `{raw}`"
        )));
    }
    let display = info
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(|name| format!("#{name}"))
        .unwrap_or_else(|| raw.to_owned());
    Ok(ResolvedTarget {
        conversation: raw.to_owned(),
        display,
        kind: TargetKind::Channel,
        reply_reference: None,
    })
}

async fn list_joined_channels(slack: &Slack) -> Result<Vec<ReachableChannel>, ConnectorError> {
    let mut by_id: BTreeMap<String, ReachableChannel> = BTreeMap::new();
    let args = [
        ("types", "public_channel,private_channel"),
        ("exclude_archived", "true"),
    ];
    let complete = scan(slack, "users.conversations", &args, "channels", |channel| {
        let text = |field: &str| {
            channel
                .get(field)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        };
        let flag = |field: &str| channel.get(field).and_then(Value::as_bool) == Some(true);
        if let (false, Some(id), Some(name)) = (flag("is_archived"), text("id"), text("name")) {
            by_id.insert(
                id.to_owned(),
                ReachableChannel {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    group: None,
                    address: format!("#{name}"),
                    is_private: flag("is_private"),
                },
            );
        }
        false
    })
    .await
    .map_err(slack_failed)?;
    if !complete {
        return Err(ConnectorError::new(format!(
            "Slack lists more channels than the {MAX_TARGET_PAGES} pages read"
        )));
    }
    let mut channels: Vec<ReachableChannel> = by_id.into_values().collect();
    channels.sort_by(|a, b| (&a.address, &a.id).cmp(&(&b.address, &b.id)));
    Ok(channels)
}

fn next_cursor(body: &Value) -> Option<String> {
    body.pointer("/response_metadata/next_cursor")
        .and_then(Value::as_str)
        .filter(|cursor| !cursor.is_empty())
        .map(str::to_owned)
}

/// Split `<channel>` or `<channel>/<thread_ts>`, rejecting empty channels and
/// malformed thread timestamps when `/` is present.
fn parse_raw_conversation(raw: &str) -> Result<(&str, Option<&str>), TargetError> {
    let (channel, thread) = split_conversation(raw);
    if channel.is_empty() {
        return Err(TargetError::NotFound(format!(
            "invalid conversation target `{raw}`"
        )));
    }
    if let Some(ts) = thread
        && (ts.is_empty()
            || !ts.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            || ts_micros(ts).is_none())
    {
        return Err(TargetError::NotFound(format!(
            "invalid conversation thread target `{raw}`"
        )));
    }
    Ok((channel, thread))
}

#[cfg(test)]
mod tests {
    use super::parse_raw_conversation;

    #[test]
    fn parse_raw_conversation_accepts_channels_and_valid_threads_only() {
        assert_eq!(parse_raw_conversation("C123"), Ok(("C123", None)));
        assert_eq!(
            parse_raw_conversation("C123/1700000000.000100"),
            Ok(("C123", Some("1700000000.000100")))
        );
        assert!(parse_raw_conversation("").is_err());
        assert!(parse_raw_conversation("/1700.1").is_err());
        assert!(parse_raw_conversation("C123/").is_err());
        assert!(parse_raw_conversation("C123/not-a-ts").is_err());
        assert!(parse_raw_conversation("C123/1700000000.000100/extra").is_err());
    }
}
