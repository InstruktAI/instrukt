//! Reading a channel that has, or could have, one agent
//! (`instrukt company read`): one thread, or the top level, a page at a time.
//! It changes nothing about what counts as given.
use instrukt_connector::{ChannelPost, TopLevel};
use instrukt_runner::state::StateError;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::_outbound::{OutreachContext, open_outreach_connector};
use super::_scope::BindingScope;
use super::_speaker::conversation_binding;
use super::ConversationError;

/// How many messages one page shows.
const PAGE: usize = 50;

/// What to read, as the caller names it.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadChannelRequest<'a> {
    /// The channel by its address or id; the calling agent's own when omitted.
    pub channel: Option<&'a str>,
    /// The message the thread started with; the top level when omitted.
    pub thread: Option<&'a str>,
    /// Show what was written before this message.
    pub before: Option<&'a str>,
}

/// One page of a channel's messages, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPage {
    pub company: String,
    pub connector: String,
    pub channel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    pub messages: Vec<ReadMessage>,
    /// What `--before` takes to show the page before this one; absent when
    /// there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadMessage {
    pub id: String,
    pub speaker: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Whether an agent of the company posted it.
    pub agent: bool,
    pub at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<Timestamp>,
    pub removed: bool,
    pub text: String,
    pub files: Vec<String>,
    /// How many replies the thread under it has.
    pub replies: u64,
}

/// The newest page of the requested place, or the one before `before`.
pub fn read_channel(
    ctx: &OutreachContext<'_>,
    request: ReadChannelRequest<'_>,
) -> Result<ChannelPage, ConversationError> {
    let refused = |cause: String| ConversationError::Refused(cause);
    let resolved = open_outreach_connector(ctx, "company.read")?;
    let history = resolved.client.channel_history().ok_or_else(|| {
        refused(format!(
            "connector `{}` cannot read a channel as a whole",
            resolved.connector
        ))
    })?;
    let channel = match request.channel {
        Some(named) => {
            let reached = instrukt_outside::runtime::block_on(resolved.client.list_channels())
                .map_err(|error| refused(error.to_string()))??;
            // Only a channel the app is in, never a direct message.
            reached
                .into_iter()
                .find(|channel| channel.id == named || channel.address == named)
                .map(|channel| channel.id)
                .ok_or_else(|| {
                    refused(format!(
                        "`{named}` is no channel this connector reaches; `instrukt company channels` lists them"
                    ))
                })?
        }
        None => own_channel(ctx)?,
    };
    instrukt_outside::runtime::block_on(async {
        let mut posts = match request.thread {
            Some(root) => {
                let mut posts = history.thread(&channel, root).await?;
                if posts.is_empty() {
                    return Err(refused(format!(
                        "no thread starts with message `{root}` in channel `{channel}`"
                    )));
                }
                if let Some(before) = request.before {
                    let end = posts
                        .iter()
                        .position(|post| post.id == before)
                        .ok_or_else(|| {
                            refused(format!("message `{before}` is not in the thread `{root}`"))
                        })?;
                    posts.truncate(end);
                }
                posts
            }
            None => {
                let page = TopLevel::Page {
                    before: request.before,
                    limit: PAGE + 1,
                };
                let mut posts = history.top_level(&channel, page).await?;
                posts.reverse();
                posts
            }
        };
        let earlier = posts.len() > PAGE;
        let posts = posts.split_off(posts.len().saturating_sub(PAGE));
        Ok(ChannelPage {
            company: resolved.company.to_string(),
            connector: resolved.connector.clone(),
            channel,
            thread: request.thread.map(str::to_owned),
            earlier: posts
                .first()
                .filter(|_| earlier)
                .map(|post| post.id.clone()),
            messages: history
                .described(&posts)
                .await
                .into_iter()
                .zip(posts)
                .map(|(message, post)| shown(message, post))
                .collect(),
        })
    })
    .map_err(|error| refused(error.to_string()))?
}

fn shown(message: instrukt_connector::Earlier, post: ChannelPost) -> ReadMessage {
    ReadMessage {
        id: post.id,
        speaker: message.speaker,
        email: message.email,
        agent: post.own,
        at: post.written_at,
        edited_at: post.edited_at,
        text: if post.removed {
            String::new()
        } else {
            message.text
        },
        removed: post.removed,
        files: post.files,
        replies: post.replies,
    }
}

/// The channel the calling session is the one agent of.
fn own_channel(ctx: &OutreachContext<'_>) -> Result<String, ConversationError> {
    let binding = match ctx.caller {
        Some(session) => conversation_binding(ctx.home, session).map_err(StateError::from)?,
        None => None,
    };
    binding
        .filter(|binding| binding.session_scope == BindingScope::Channel)
        .map(|binding| binding.conversation)
        .ok_or_else(|| {
            ConversationError::Refused(
                "this session is not the agent of a channel; name the channel with `--channel`"
                    .into(),
            )
        })
}
