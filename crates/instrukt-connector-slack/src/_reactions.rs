//! Placing a requested reaction on one existing message with `reactions.add`
//! under `reactions:write` (`project/instrukt/spec/feature/company/slack-connector`,
//! Reactions).
//!
//! Invariants:
//! - The message is its channel and its own `ts`, passed on unchanged. The
//!   thread a conversation or a link names never selects a message.
//! - Only Slack's `ok: true` confirms a reaction, and only `already_reacted`
//!   reports it as already present.
use instrukt_connector::{
    ConnectorError, MessageAddress, ReactionReceipt, TargetError, TargetSpec,
};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::_targets::resolve_target;
use crate::{Slack, SlackError, slack_failed, split_conversation};

/// The emoji a check mark is on Slack, placed when the caller names none.
const CHECK_MARK: &str = "white_check_mark";

/// How many digits of a `ts` follow its point, and end a link's message part.
const TS_FRACTION: usize = 6;

#[derive(Serialize)]
struct AddReactionRequest<'a> {
    channel: &'a str,
    timestamp: &'a str,
    name: &'a str,
}

/// `ok` is required: the client library passes on an empty body, and an
/// `ok: false` that names no error, as a decoded answer.
#[derive(Deserialize)]
struct AddReactionResponse {
    ok: bool,
}

/// One message as Slack names it, in the conversation the caller gave.
#[derive(Debug, PartialEq, Eq)]
struct SlackMessage {
    conversation: String,
    ts: String,
}

pub(crate) async fn react(
    slack: &Slack,
    address: MessageAddress<'_>,
    reaction: Option<&str>,
) -> Result<ReactionReceipt, ConnectorError> {
    let message = slack_message(address)?;
    let name = emoji_name(reaction)?;
    resolve_target(
        slack,
        &TargetSpec::Conversation(message.conversation.clone()),
    )
    .await
    .map_err(|error| match error {
        TargetError::Provider(error) => error,
        unreachable => ConnectorError::new(unreachable.to_string()),
    })?;
    let (channel, _) = split_conversation(&message.conversation);
    let request = AddReactionRequest {
        channel,
        timestamp: &message.ts,
        name,
    };
    let answer = slack
        .api
        .post_json::<_, AddReactionResponse>("reactions.add", &request)
        .await;
    let already_present = match answer {
        Ok(AddReactionResponse { ok: true }) => false,
        Ok(AddReactionResponse { ok: false }) => {
            return Err(ConnectorError::new(
                "Slack reactions.add did not confirm the reaction",
            ));
        }
        Err(SlackError::Api { cause, .. }) if cause == "already_reacted" => true,
        Err(SlackError::Api { method, cause }) if cause == "missing_scope" => {
            return Err(ConnectorError::new(format!(
                "Slack {method}: missing_scope (the Slack app lacks `reactions:write`; {})",
                crate::_manifest::GRANT_SCOPES
            )));
        }
        Err(error) => return Err(slack_failed(error)),
    };
    Ok(ReactionReceipt {
        conversation: channel.to_owned(),
        message: message.ts,
        reaction: name.to_owned(),
        already_present,
    })
}

fn slack_message(address: MessageAddress<'_>) -> Result<SlackMessage, ConnectorError> {
    match address {
        MessageAddress::InConversation {
            conversation,
            message,
        } => {
            if !is_ts(message) {
                return Err(ConnectorError::new(format!(
                    "`{message}` is not a Slack message id; expected the `message=<id>` of an envelope, such as `1700000000.000100`"
                )));
            }
            Ok(SlackMessage {
                conversation: conversation.to_owned(),
                ts: message.to_owned(),
            })
        }
        MessageAddress::Link(link) => linked_message(link).ok_or_else(|| {
            ConnectorError::new(format!(
                "`{link}` is not a link to a Slack message; expected `https://<workspace>.slack.com/archives/<channel>/p<digits>`"
            ))
        }),
    }
}

/// The message a Slack message link's path names. A reply's link also carries
/// its thread in the query, which names another message and is not read.
fn linked_message(link: &str) -> Option<SlackMessage> {
    let url = Url::parse(link).ok()?;
    if url.scheme() != "https" || !url.host_str()?.ends_with(".slack.com") {
        return None;
    }
    let mut path = url.path().trim_end_matches('/').split('/').skip(1);
    let (Some("archives"), Some(channel), Some(message), None) =
        (path.next(), path.next(), path.next(), path.next())
    else {
        return None;
    };
    let digits = message.strip_prefix('p')?;
    let (seconds, fraction) = digits.split_at_checked(digits.len().checked_sub(TS_FRACTION)?)?;
    let ts = format!("{seconds}.{fraction}");
    let channel_id = !channel.is_empty() && channel.bytes().all(|b| b.is_ascii_alphanumeric());
    (channel_id && is_ts(&ts)).then(|| SlackMessage {
        conversation: channel.to_owned(),
        ts,
    })
}

/// Whether `text` has the shape of a Slack message's own time.
fn is_ts(text: &str) -> bool {
    text.split_once('.').is_some_and(|(seconds, fraction)| {
        !seconds.is_empty()
            && fraction.len() == TS_FRACTION
            && [seconds, fraction]
                .iter()
                .all(|part| part.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The Slack emoji name a caller means: the check mark by default, and a
/// written `:name:` without its colons.
fn emoji_name(reaction: Option<&str>) -> Result<&str, ConnectorError> {
    let Some(raw) = reaction else {
        return Ok(CHECK_MARK);
    };
    let trimmed = raw.trim();
    let name = trimmed
        .strip_prefix(':')
        .and_then(|rest| rest.strip_suffix(':'))
        .unwrap_or(trimmed);
    if name.is_empty() {
        return Err(ConnectorError::new("the reaction name must not be empty"));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::{SlackMessage, emoji_name, linked_message, slack_message};
    use instrukt_connector::MessageAddress;

    fn message(conversation: &str, ts: &str) -> Option<SlackMessage> {
        Some(SlackMessage {
            conversation: conversation.into(),
            ts: ts.into(),
        })
    }

    #[test]
    fn a_reply_link_names_the_reply_and_not_its_thread() {
        assert_eq!(
            linked_message(
                "https://example.slack.com/archives/C1/p1700000005000200?thread_ts=1700000000.000100&cid=C1"
            ),
            message("C1", "1700000005.000200")
        );
    }

    #[test]
    fn a_channel_link_names_no_message() {
        assert_eq!(
            linked_message("https://example.slack.com/archives/C1"),
            None
        );
    }

    #[test]
    fn a_link_with_a_cut_off_message_part_names_no_message() {
        assert_eq!(
            linked_message("https://example.slack.com/archives/C1/p000200"),
            None
        );
    }

    #[test]
    fn a_link_to_another_host_names_no_message() {
        assert_eq!(
            linked_message("https://slack.com.example.com/archives/C1/p1700000005000200"),
            None
        );
    }

    #[test]
    fn a_message_id_is_passed_on_unchanged() {
        assert_eq!(
            slack_message(MessageAddress::InConversation {
                conversation: "C1/1700000000.000100",
                message: "1700000005.000200",
            })
            .ok(),
            message("C1/1700000000.000100", "1700000005.000200")
        );
    }

    #[test]
    fn a_shortened_message_id_is_refused() {
        // Slack reads a shorter fraction as another time.
        assert!(
            slack_message(MessageAddress::InConversation {
                conversation: "C1",
                message: "1700000005.0002",
            })
            .is_err()
        );
    }

    #[test]
    fn a_reaction_name_loses_only_its_surrounding_colons() {
        assert_eq!(
            emoji_name(Some(":wave::skin-tone-2:")).unwrap(),
            "wave::skin-tone-2"
        );
    }

    #[test]
    fn a_reaction_name_of_only_colons_is_refused() {
        assert!(emoji_name(Some("::")).is_err());
    }
}
