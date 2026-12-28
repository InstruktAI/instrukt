//! Placing a reaction someone asked for on one existing message
//! (`instrukt company react`), through the calling session's bound
//! `(company, connector)` or an explicit `--company` and `--connector`
//! (`project/instrukt/spec/feature/company/conversations`, Reaction on a message).
use instrukt_connector::MessageAddress;
use instrukt_core::config::SessionScope;
use instrukt_runner::state::StateError;
use serde::{Deserialize, Serialize};

use super::_binding::provider_conversation;
use super::_outbound::{OutreachContext, open_outreach_connector};
use super::_speaker::conversation_binding;
use super::ConversationError;

/// The one message to react to, as the caller names it, and the reaction.
pub enum ReactionRequest<'a> {
    /// A message by its id. Without `conversation` it is one of the
    /// conversation the calling session is bound to.
    Message {
        message: &'a str,
        conversation: Option<&'a str>,
    },
    /// A message by the provider's link to it.
    Link(&'a str),
}

/// Summary of a reaction the provider confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacedReaction {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub message: String,
    pub reaction: String,
    pub already_present: bool,
}

/// Place `reaction`, or the connector's check mark, on the requested message.
/// The connector owns the message's address and its confirmation; nothing is
/// stored, retried or settled here.
pub fn place_reaction(
    ctx: &OutreachContext<'_>,
    request: ReactionRequest<'_>,
    reaction: Option<&str>,
) -> Result<PlacedReaction, ConversationError> {
    let bound;
    let address = match request {
        ReactionRequest::Link(link) => MessageAddress::Link(link.trim()),
        ReactionRequest::Message {
            message,
            conversation,
        } => {
            let conversation = match conversation {
                Some(named) => named.trim(),
                None => {
                    bound = bound_conversation(ctx)?;
                    provider_conversation(&bound)
                }
            };
            MessageAddress::InConversation {
                conversation,
                message: message.trim(),
            }
        }
    };
    let target = open_outreach_connector(ctx, "company.react")?;
    let receipt = instrukt_outside::runtime::block_on(target.client.react(address, reaction))
        .map_err(|err| ConversationError::Refused(err.to_string()))??;
    Ok(PlacedReaction {
        company: target.company.to_string(),
        connector: target.connector,
        conversation: receipt.conversation,
        message: receipt.message,
        reaction: receipt.reaction,
        already_present: receipt.already_present,
    })
}

/// The one conversation the calling session is bound to. A session serving a
/// whole connector, and a caller without a binding, has none to assume.
fn bound_conversation(ctx: &OutreachContext<'_>) -> Result<String, ConversationError> {
    let binding = match ctx.caller {
        Some(session) => conversation_binding(ctx.home, session).map_err(StateError::from)?,
        None => None,
    };
    binding
        .filter(|binding| binding.session_scope == SessionScope::Conversation)
        .map(|binding| binding.conversation)
        .ok_or_else(|| {
            ConversationError::Refused(
                "this session is not bound to one conversation; name the message's conversation with `--conversation`, or the message with `--link`".into(),
            )
        })
}
