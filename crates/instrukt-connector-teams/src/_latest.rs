//! Whether an edited message was the latest a person had written in its
//! conversation, from the discussion the installed consent already covers.
use instrukt_connector::{ConnectorError, RequestContext};
use jiff::Timestamp;
use teams_protocol::{GraphChatMessage, GraphMessageAuthor, GraphMessageType, ProtocolError};
use url::Url;

use crate::_context::{CHAT_PAGE_SIZE, CaptureInputs};
use crate::_intake::{
    TeamsTarget, message_time, parse_verified_destination, resolve_team_aad_group_id,
};
use crate::_outside::{
    BoundedPager, PageLoopError, collect_bounded_pages, connector_error, with_wait_scope,
};

pub(crate) async fn latest_when_edited(
    inputs: &CaptureInputs<'_>,
    conversation: &str,
    message: &str,
    edited_at: Timestamp,
    context: RequestContext<'_>,
) -> Result<bool, ConnectorError> {
    with_wait_scope(async move {
        let (_envelope, dest, service_url) = parse_verified_destination(
            inputs.registration,
            inputs.tenant_id,
            inputs.bot_app_id,
            conversation,
            context,
        )?;
        // Without its time, intake could not tell when the message was written.
        if message_time(message).is_none() {
            return Ok(false);
        }
        let edited = Edited { message, edited_at };
        let read = match &dest.target {
            // No consent covers reading a personal chat.
            TeamsTarget::Personal { .. } => return Ok(false),
            TeamsTarget::GroupChat { chat_id } => in_group_chat(inputs, chat_id, edited).await,
            TeamsTarget::Channel {
                team_id,
                team_aad_group_id,
                channel_id,
                thread_root_id,
            } => {
                let channel = Channel {
                    service_url: &service_url,
                    team_id,
                    team_aad_group_id: team_aad_group_id.as_deref(),
                    channel_id,
                };
                in_channel(inputs, channel, thread_root_id, edited).await
            }
        };
        match read {
            Err(error) if error.wait.is_none() => {
                tracing::warn!(target: "instrukt_connector_teams", event = "connector_latest_unestablished", %error);
                Ok(false)
            }
            read => read,
        }
    })
    .await
}

#[derive(Clone, Copy)]
struct Edited<'a> {
    message: &'a str,
    edited_at: Timestamp,
}

impl Edited<'_> {
    /// Whether a person wrote one of `later`, messages from after the edited
    /// one, before its edit.
    fn overtaken_by<'m>(&self, mut later: impl Iterator<Item = &'m GraphChatMessage>) -> bool {
        later.any(|item| {
            !item.deleted
                && item.message_type == GraphMessageType::Message
                && matches!(item.from, GraphMessageAuthor::User { .. })
                && item.created_at.is_none_or(|at| at <= self.edited_at)
        })
    }

    /// Whether `listing`, in any order, holds the message and nothing a person
    /// wrote between it and its edit.
    fn is_latest_of(&self, listing: &[GraphChatMessage]) -> bool {
        let written_at = listing
            .iter()
            .find(|item| item.id == self.message)
            .and_then(|item| item.created_at);
        written_at.is_some_and(|written_at| {
            !self.overtaken_by(listing.iter().filter(|item| {
                item.id != self.message && item.created_at.is_none_or(|at| at >= written_at)
            }))
        })
    }
}

struct Channel<'a> {
    service_url: &'a Url,
    team_id: &'a str,
    team_aad_group_id: Option<&'a str>,
    channel_id: &'a str,
}

/// Read the chat newest first, back to the message.
async fn in_group_chat(
    inputs: &CaptureInputs<'_>,
    chat_id: &str,
    edited: Edited<'_>,
) -> Result<bool, ConnectorError> {
    let mut pager = BoundedPager::new();
    loop {
        let page = pager
            .next_page(|next| async move {
                let page = inputs
                    .graph
                    .list_chat_messages_page(inputs.creds, chat_id, CHAT_PAGE_SIZE, next.as_deref())
                    .await?;
                Ok::<_, ProtocolError>((page.items, page.next_link))
            })
            .await
            .map_err(unread)?;
        let Some(page) = page else {
            return Ok(false);
        };
        let found = page.iter().position(|item| item.id == edited.message);
        if edited.overtaken_by(page.iter().take(found.unwrap_or(page.len()))) {
            return Ok(false);
        }
        if found.is_some() {
            return Ok(true);
        }
    }
}

/// Read the thread and, for a message at the top of the channel, the
/// channel's most recently active posts.
async fn in_channel(
    inputs: &CaptureInputs<'_>,
    channel: Channel<'_>,
    root: &str,
    edited: Edited<'_>,
) -> Result<bool, ConnectorError> {
    let team = resolve_team_aad_group_id(
        inputs.connector,
        inputs.creds,
        channel.service_url,
        channel.team_id,
        channel.team_aad_group_id,
    )
    .await
    .map_err(connector_error)?;
    let team = team.as_str();
    let is_root = root == edited.message;
    if is_root {
        let posts = inputs
            .graph
            .list_channel_messages(inputs.creds, team, channel.channel_id, CHAT_PAGE_SIZE)
            .await
            .map_err(connector_error)?;
        if !edited.is_latest_of(&posts) {
            return Ok(false);
        }
    }
    let replies = collect_bounded_pages(|next| async move {
        let page = inputs
            .graph
            .list_channel_replies_page(
                inputs.creds,
                team,
                channel.channel_id,
                root,
                CHAT_PAGE_SIZE,
                next.as_deref(),
            )
            .await?;
        Ok::<_, ProtocolError>((page.items, page.next_link))
    })
    .await
    .map_err(unread)?;
    Ok(if is_root {
        !edited.overtaken_by(replies.iter())
    } else {
        edited.is_latest_of(&replies)
    })
}

fn unread(error: PageLoopError<ProtocolError>) -> ConnectorError {
    match error {
        PageLoopError::BudgetExceeded => {
            ConnectorError::new("discussion pagination exceeded maximum page budget")
        }
        PageLoopError::Cycle => ConnectorError::new("discussion continuation cycle detected"),
        PageLoopError::Inner(error) => connector_error(error),
    }
}
