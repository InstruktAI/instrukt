//! Reading the personal chat between the bot and one member back through
//! Microsoft Graph.
//!
//! - Reading needs the tenant's `Chat.Read.WhereInstalled` consent, which is
//!   optional. A chat that cannot be read is never taken for an empty one.
//! - A member's message reaches the agent whether or not the chat can be read.
//!   Only a temporary failure makes it wait, as in a shared conversation.
//! - Graph returns no `channelData`, so only the bot's posts that carry their
//!   marker in an Adaptive Card element can be told apart there. Every other
//!   post of the bot's in a personal chat is an answer to that person or a
//!   private notice, and is left out.

use instrukt_connector::{
    CapturedSource, ConnectorError, ContextDecision, ContextScope, ContextSelector, Earlier,
    EarlierFact,
};
use jiff::{SignedDuration, Timestamp};
use teams_protocol::{
    BotCredentials, GraphAttachment, GraphChatMessage, GraphClient, GraphMessageAuthor,
    GraphMessageType, GraphPage, ProtocolError,
};

use crate::_context::{
    CHAT_PAGE_SIZE, CaptureInputs, decode_origin_from_message, is_own_bot_message,
    render_message_text,
};
use crate::_intake::message_time;
use crate::_outbound::OUTREACH_TEXT_BLOCK_ID;
use crate::_outside::{BoundedPager, PageLoopError, connector_error};

/// Why a personal chat could not be read.
pub(crate) enum Unreadable {
    /// The tenant has not consented to it.
    NotConsented,
    /// Graph has no chat of that name.
    Unknown,
    /// Asking again can succeed.
    Temporary(ConnectorError),
    Failed(ConnectorError),
}

impl Unreadable {
    fn from_protocol(error: ProtocolError) -> Self {
        match error {
            ProtocolError::Forbidden { status: 403, .. } => Self::NotConsented,
            ProtocolError::NotFound { .. } => Self::Unknown,
            error if error.is_transient() => Self::Temporary(connector_error(error)),
            error => Self::Failed(connector_error(error)),
        }
    }
}

impl From<Unreadable> for ConnectorError {
    fn from(unreadable: Unreadable) -> Self {
        match unreadable {
            Unreadable::NotConsented => ConnectorError::new(
                "Microsoft does not let this app read its personal chats; a tenant administrator grants `Chat.Read.WhereInstalled`",
            ),
            Unreadable::Unknown => {
                ConnectorError::new("Microsoft Graph does not find the personal chat with them")
            }
            Unreadable::Temporary(error) | Unreadable::Failed(error) => error,
        }
    }
}

/// Graph's id of the personal chat between `member` and the bot. It differs
/// from the Bot Connector's conversation id (`a:…`), which Graph does not know.
fn graph_chat_id(creds: &BotCredentials, member: &str) -> String {
    format!(
        "19:{}_{}@unq.gbl.spaces",
        member.to_ascii_lowercase(),
        creds.app_id.to_ascii_lowercase()
    )
}

async fn read_page(
    graph: &GraphClient,
    creds: &BotCredentials,
    member: &str,
    next: Option<&str>,
) -> Result<GraphPage<GraphChatMessage>, ProtocolError> {
    graph
        .list_chat_messages_page(creds, &graph_chat_id(creds, member), CHAT_PAGE_SIZE, next)
        .await
}

/// Whether anyone, the bot included, has written in the personal chat with
/// `member`.
pub(crate) async fn begun(
    graph: &GraphClient,
    creds: &BotCredentials,
    member: &str,
) -> Result<bool, Unreadable> {
    let page = read_page(graph, creds, member, None)
        .await
        .map_err(Unreadable::from_protocol)?;
    // A further page already shows that people have been writing there.
    Ok(page.next_link.is_some()
        || page
            .items
            .iter()
            .any(|message| message.message_type == GraphMessageType::Message))
}

/// A question or message of the bot's that a session sent here on its own
/// account, as opposed to an answer or a private notice.
fn is_outreach(message: &GraphChatMessage) -> bool {
    message.attachments.iter().any(|attachment| {
        let GraphAttachment::AdaptiveCard { text_block_ids, .. } = attachment else {
            return false;
        };
        text_block_ids
            .iter()
            .any(|id| id == OUTREACH_TEXT_BLOCK_ID || crate::decode_post_origin_id(id).is_some())
    })
}

/// How far Graph's time of a message may lie from the notification's.
const CLOCK_SKEW: SignedDuration = SignedDuration::from_secs(10);

/// The position in `messages`, newest first, of the message a person wrote at
/// `written_at`: by its id, or else the person's message closest to that time,
/// since a personal chat can name it differently in Graph. `None` when Graph
/// does not list it yet.
fn addressed_position(
    messages: &[GraphChatMessage],
    id: &str,
    written_at: Timestamp,
) -> Option<usize> {
    messages
        .iter()
        .position(|message| message.id == id)
        .or_else(|| {
            messages
                .iter()
                .enumerate()
                .filter(|(_, message)| is_person(message))
                .filter_map(|(at, message)| {
                    Some((at, message.created_at?.duration_since(written_at).abs()))
                })
                .filter(|(_, distance)| *distance <= CLOCK_SKEW)
                .min_by_key(|(_, distance)| *distance)
                .map(|(at, _)| at)
        })
}

fn is_person(message: &GraphChatMessage) -> bool {
    message.message_type == GraphMessageType::Message
        && matches!(message.from, GraphMessageAuthor::User { .. })
}

/// Offer what the bot was made to say in this chat since the person last wrote,
/// newest first. The text and files of the addressed message are those of the
/// notification.
pub(crate) async fn capture(
    inputs: &CaptureInputs<'_>,
    member: &str,
    message_id: &str,
    text: &str,
    activity_at: Timestamp,
    selector: &mut dyn ContextSelector,
) -> Result<CapturedSource, ConnectorError> {
    let written_at = message_time(message_id).unwrap_or(activity_at);
    let earlier = match offer_earlier(inputs, member, message_id, written_at, selector).await {
        Ok(earlier) => earlier,
        Err(Unreadable::Temporary(error)) => return Err(error),
        Err(unreadable) => {
            if !matches!(unreadable, Unreadable::NotConsented) {
                let error = ConnectorError::from(unreadable);
                tracing::warn!(
                    target: "instrukt::connector::teams",
                    event = "personal_chat_unreadable",
                    message = message_id,
                    error = %error,
                );
            }
            Vec::new()
        }
    };
    Ok(CapturedSource {
        display: None,
        fallback_label: Some("Teams personal chat".to_owned()),
        text: text.to_owned(),
        selected_newest_first: earlier,
        attachments: None,
    })
}

async fn offer_earlier(
    inputs: &CaptureInputs<'_>,
    member: &str,
    message_id: &str,
    written_at: Timestamp,
    selector: &mut dyn ContextSelector,
) -> Result<Vec<Earlier>, Unreadable> {
    let mut pager = BoundedPager::new();
    let mut addressed_seen = false;
    let mut taken = Vec::new();
    loop {
        let page = pager
            .next_page(|next| async move {
                let page = read_page(inputs.graph, inputs.creds, member, next.as_deref()).await?;
                Ok::<_, ProtocolError>((page.items, page.next_link))
            })
            .await;
        let page = match page {
            Ok(Some(page)) => page,
            Ok(None) => return Ok(taken),
            Err(PageLoopError::Inner(error)) => return Err(Unreadable::from_protocol(error)),
            // Whatever lies further back than the page bound is left out.
            Err(PageLoopError::BudgetExceeded | PageLoopError::Cycle) => return Ok(taken),
        };
        let addressed = if addressed_seen {
            None
        } else {
            addressed_position(&page, message_id, written_at)
        };
        for (position, message) in page.iter().enumerate() {
            let earlier = match addressed {
                Some(addressed) => position > addressed,
                None => addressed_seen || message.created_at.is_some_and(|at| at < written_at),
            };
            if !earlier {
                continue;
            }
            let own = is_own_bot_message(message, inputs.bot_app_id);
            if message.deleted || !(own && is_outreach(message) || is_person(message)) {
                continue;
            }
            let origin = decode_origin_from_message(message, inputs.bot_app_id);
            match selector.consider(&EarlierFact {
                id: Some(&message.id),
                own,
                origin: &origin,
                // Whatever a person writes here is written to the bot.
                addressed: !own,
                scope: ContextScope::Conversation,
            }) {
                ContextDecision::Take => taken.push(Earlier {
                    id: Some(message.id.clone()),
                    speaker: speaker(message),
                    email: None,
                    own,
                    at: message.created_at,
                    text: render_message_text(message, own),
                    answer_to: None,
                }),
                ContextDecision::Skip => {}
                ContextDecision::Stop => return Ok(taken),
            }
        }
        addressed_seen |= addressed.is_some();
    }
}

fn speaker(message: &GraphChatMessage) -> String {
    let (id, name) = match &message.from {
        GraphMessageAuthor::User { id, display_name }
        | GraphMessageAuthor::Application {
            id, display_name, ..
        } => (id.as_str(), display_name.as_deref()),
        GraphMessageAuthor::Unknown => ("unknown", None),
    };
    name.map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(id)
        .to_owned()
}

/// Refuse unless the chat with `member` can be read, so that no question goes
/// out whose answer could not be recognized.
pub(crate) async fn require_readable(
    graph: &GraphClient,
    creds: &BotCredentials,
    member: &str,
) -> Result<(), ConnectorError> {
    begun(graph, creds, member).await?;
    Ok(())
}
