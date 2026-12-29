//! Placing a requested reaction on one existing message, as the bot itself,
//! through the Bot Connector (`project/instrukt/spec/feature/company/teams-conversations`,
//! Reactions).
//!
//! Invariants:
//! - The message is the one the caller named. Nothing here derives another from
//!   its thread, its time or the reference held for its conversation.
//! - Its conversation is confirmed as an outreach target is, and never replaced.
//! - Only a success status confirms a reaction. Teams does not tell a new one
//!   from one that was already there.

use instrukt_connector::{
    ConnectorError, MessageAddress, ReactionReceipt, RequestContext, TargetError, TargetSpec,
};
use percent_encoding::percent_decode_str;
use teams_protocol::{ProtocolError, RequestKind, validate_id};
use url::Url;

use crate::_intake::check_registration;
use crate::_outside::{connector_error, with_wait_scope};
use crate::_personal::{PERSONAL_CHAT_SUFFIX, graph_chat_member};
use crate::_targets::{OutreachTarget, TargetInputs, locate, personal_chat_of};

/// The reaction id of the green check mark, placed when the caller names none.
const CHECK_MARK: &str = "2705_whiteheavycheckmark";

/// Microsoft's list of reaction ids.
const REACTION_LIST: &str =
    "https://learn.microsoft.com/microsoftteams/platform/agents-in-teams/teams-reactions-reference";

/// Hosts of the links that Teams copies.
const LINK_HOSTS: [&str; 2] = ["teams.microsoft.com", "teams.cloud.microsoft"];

/// The message a Teams message link names. The link itself is never requested.
pub(crate) fn linked_message(tenant: &str, link: &str) -> Result<MessageAddress, ConnectorError> {
    let unreadable = || {
        ConnectorError::new(format!(
            "`{link}` is not a link to a Teams message; expected `https://teams.microsoft.com/l/message/<conversation>/<message>?…`"
        ))
    };
    let named = LinkedMessage::parse(link).ok_or_else(unreadable)?;
    if named
        .tenant
        .is_some_and(|named| !named.eq_ignore_ascii_case(tenant))
    {
        return Err(ConnectorError::new(
            "the link is to a message of another Microsoft tenant",
        ));
    }
    let target = match named.thread_root {
        Some(root_id) => OutreachTarget::Thread {
            channel_id: named.conversation,
            root_id,
        },
        None => OutreachTarget::Channel {
            channel_id: named.conversation,
            team_id: None,
        },
    };
    Ok(MessageAddress {
        conversation: target.conversation_id(),
        message: named.message,
    })
}

struct LinkedMessage {
    conversation: String,
    message: String,
    /// The post a channel message's thread began with. Absent for a chat.
    thread_root: Option<String>,
    tenant: Option<String>,
}

impl LinkedMessage {
    fn parse(link: &str) -> Option<Self> {
        let url = Url::parse(link).ok()?;
        if url.scheme() != "https" || !LINK_HOSTS.contains(&url.host_str()?) {
            return None;
        }
        let mut path = url.path().trim_end_matches('/').split('/').skip(1);
        let (Some("l"), Some("message"), Some(conversation), Some(message), None) = (
            path.next(),
            path.next(),
            path.next(),
            path.next(),
            path.next(),
        ) else {
            return None;
        };
        let conversation = percent_decode_str(conversation).decode_utf8().ok()?;
        if !conversation.starts_with("19:") || conversation.contains(';') {
            return None;
        }
        validate_id(&conversation, "conversation id").ok()?;
        let in_chat = match single(&url, "context")? {
            Some(context) => serde_json::from_str::<serde_json::Value>(&context)
                .is_ok_and(|context| context["contextType"] == "chat"),
            None => false,
        };
        let thread_root = single(&url, "parentMessageId")?;
        if !is_message_time(message) || !thread_root.as_deref().is_none_or(is_message_time) {
            return None;
        }
        Some(Self {
            conversation: conversation.into_owned(),
            message: message.to_owned(),
            thread_root: thread_root.filter(|_| !in_chat),
            tenant: single(&url, "tenantId")?,
        })
    }
}

/// The value of query parameter `name`: `Some(None)` without one, `None` when
/// the link gives several.
fn single(url: &Url, name: &str) -> Option<Option<String>> {
    let mut values = url
        .query_pairs()
        .filter(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned());
    let first = values.next();
    values.next().is_none().then_some(first)
}

/// Whether `id` is a message id as links carry it, a time in milliseconds.
fn is_message_time(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

/// The reaction id a caller means: the check mark by default.
fn reaction_id(reaction: Option<&str>) -> Result<&str, ConnectorError> {
    let id = reaction.unwrap_or(CHECK_MARK).trim();
    let known_form = !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'));
    if !known_form {
        return Err(ConnectorError::new(format!(
            "`{id}` is not a Teams reaction id, such as `like`; Microsoft lists them at {REACTION_LIST}"
        )));
    }
    Ok(id)
}

pub(crate) async fn react(
    inputs: &TargetInputs<'_>,
    address: &MessageAddress,
    reaction: Option<&str>,
    context: RequestContext<'_>,
) -> Result<ReactionReceipt, ConnectorError> {
    let message = validate_id(&address.message, "message id").map_err(|_| {
        ConnectorError::new(format!(
            "`{}` is not a Teams message id; expected the `message=<id>` of an envelope",
            address.message
        ))
    })?;
    let reaction = reaction_id(reaction)?;
    with_wait_scope(async move {
        let (conversation, service_url) =
            confirmed_conversation(inputs, &address.conversation, message, context)
                .await
                .map_err(|error| match error {
                    TargetError::Provider(error) => error,
                    unreachable => ConnectorError::new(unreachable.to_string()),
                })?;
        inputs
            .connector
            .add_reaction(
                &inputs.standing.bot_credentials,
                &service_url,
                &conversation,
                message,
                reaction,
            )
            .await
            .map_err(unconfirmed)?;
        Ok(ReactionReceipt {
            conversation,
            message: message.to_owned(),
            reaction: reaction.to_owned(),
            already_present: None,
        })
    })
    .await
}

/// The Bot Connector's id of the conversation that holds `message`, confirmed
/// by Microsoft, and where it is served.
async fn confirmed_conversation(
    inputs: &TargetInputs<'_>,
    conversation: &str,
    message: &str,
    context: RequestContext<'_>,
) -> Result<(String, Url), TargetError> {
    // A link names a personal chat as Graph does, and no reference is held
    // under that name.
    if conversation.ends_with(PERSONAL_CHAT_SUFFIX) {
        check_registration(inputs.registration, context)?;
        let member =
            graph_chat_member(&inputs.standing.bot_credentials, conversation).ok_or_else(|| {
                TargetError::NotFound(
                    "that message is in a personal chat this bot is not part of".into(),
                )
            })?;
        return personal_chat_of(inputs, member).await;
    }
    let spec = TargetSpec::Conversation(conversation.to_owned());
    let located = locate(inputs, &spec, context).await?;
    let holding = match located.target {
        // Only the post a thread begins with is a message of the channel itself.
        OutreachTarget::Channel { channel_id, .. } => OutreachTarget::Thread {
            channel_id,
            root_id: message.to_owned(),
        },
        target => target,
    };
    Ok((holding.conversation_id(), located.service_url))
}

/// Why Teams did not confirm the reaction.
fn unconfirmed(error: ProtocolError) -> ConnectorError {
    const REACTION: &str = RequestKind::ConnectorReaction.as_str();
    let cause = match &error {
        ProtocolError::Forbidden {
            operation: REACTION,
            status: 403,
        }
        | ProtocolError::NotFound {
            operation: REACTION,
        } => Some(
            "Teams did not place the reaction: the message does not exist there or was deleted, or the app is no longer in that conversation".to_owned(),
        ),
        ProtocolError::Forbidden {
            operation: REACTION,
            status,
        } => Some(format!(
            "Teams did not accept the reaction (HTTP {status}); check the message id, and the reaction id against {REACTION_LIST}"
        )),
        ProtocolError::RateLimited {
            operation: REACTION,
        } => Some(
            "Teams did not place the reaction: this app reacts too fast; ask again in a moment"
                .to_owned(),
        ),
        ProtocolError::UncertainWrite { .. } => Some(
            "Teams did not confirm the reaction, which may have been placed; asking again cannot place it twice".to_owned(),
        ),
        _ => None,
    };
    let refused = connector_error(error);
    match cause {
        Some(cause) => ConnectorError { cause, ..refused },
        None => refused,
    }
}

#[cfg(test)]
mod tests {
    use super::{linked_message, reaction_id};

    const TENANT: &str = "11111111-1111-4111-8111-111111111111";

    fn named(link: &str) -> Option<(String, String)> {
        linked_message(TENANT, link)
            .ok()
            .map(|address| (address.conversation, address.message))
    }

    fn message(conversation: &str, id: &str) -> Option<(String, String)> {
        Some((conversation.into(), id.into()))
    }

    #[test]
    fn a_reply_link_names_the_reply_inside_its_thread() {
        assert_eq!(
            named(&format!(
                "https://teams.microsoft.com/l/message/19%3Asales%40thread.tacv2/1700000005000?tenantId={TENANT}&groupId=g&parentMessageId=1700000000000&teamName=Sales&createdTime=1700000005000"
            )),
            message(
                "19:sales@thread.tacv2;messageid=1700000000000",
                "1700000005000"
            )
        );
    }

    #[test]
    fn a_chat_link_names_the_chat_without_a_thread() {
        assert_eq!(
            named(
                "https://teams.microsoft.com/l/message/19:crew@thread.v2/1700000005000?parentMessageId=1700000000000&context=%7B%22contextType%22%3A%22chat%22%7D"
            ),
            message("19:crew@thread.v2", "1700000005000")
        );
    }

    #[test]
    fn a_link_that_names_two_threads_is_refused() {
        assert_eq!(
            named(
                "https://teams.microsoft.com/l/message/19:sales@thread.tacv2/1700000005000?parentMessageId=1700000000000&parentMessageId=1600000000000"
            ),
            None
        );
    }

    #[test]
    fn a_link_into_another_tenant_is_refused() {
        assert_eq!(
            named(
                "https://teams.microsoft.com/l/message/19:sales@thread.tacv2/1700000005000?tenantId=99999999-9999-4999-8999-999999999999"
            ),
            None
        );
    }

    #[test]
    fn a_channel_link_names_no_message() {
        assert_eq!(
            named("https://teams.microsoft.com/l/channel/19:sales@thread.tacv2/General"),
            None
        );
    }

    #[test]
    fn an_encoded_separator_cannot_add_a_thread_to_the_conversation() {
        assert_eq!(
            named(
                "https://teams.microsoft.com/l/message/19:sales@thread.tacv2%3Bmessageid%3D1/1700000005000"
            ),
            None
        );
    }

    #[test]
    fn an_emoji_is_no_reaction_id() {
        assert!(reaction_id(Some("👍")).is_err());
    }
}
