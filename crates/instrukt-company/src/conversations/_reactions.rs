//! Placing a reaction someone asked for on one existing message
//! (`instrukt company react`), through the calling session's bound
//! `(company, connector)` or an explicit `--company` and `--connector`
//! (`project/instrukt/spec/feature/company/conversations`, Reaction on a message).
use instrukt_connector::{MessageAddress, RequestContext};
use instrukt_core::config::SessionScope;
use instrukt_runner::state::StateError;
use serde::{Deserialize, Serialize};

use super::_outbound::{OutreachContext, known_conversation, open_outreach_connector};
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
    /// `None` when the provider does not tell.
    pub already_present: Option<bool>,
}

/// Place `reaction`, or the connector's check mark, on the requested message.
/// The connector owns the message's address and its confirmation; nothing is
/// stored, retried or settled here.
pub fn place_reaction(
    ctx: &OutreachContext<'_>,
    request: ReactionRequest<'_>,
    reaction: Option<&str>,
) -> Result<PlacedReaction, ConversationError> {
    let target = open_outreach_connector(ctx, "company.react")?;
    let named = match request {
        ReactionRequest::Link(link) => target.client.linked_message(link.trim())?,
        ReactionRequest::Message {
            message,
            conversation,
        } => MessageAddress {
            conversation: match conversation {
                Some(named) => named.trim().to_owned(),
                None => bound_conversation(ctx)?,
            },
            message: message.trim().to_owned(),
        },
    };
    let registration = target.registration.as_deref();
    let (conversation, held) = known_conversation(
        ctx.home,
        &target.company,
        &target.connector,
        registration,
        &named.conversation,
    )?;
    let address = MessageAddress {
        conversation,
        message: named.message,
    };
    let context = RequestContext::new(registration, held.as_deref());
    let receipt =
        instrukt_outside::runtime::block_on(target.client.react(&address, reaction, context))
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
