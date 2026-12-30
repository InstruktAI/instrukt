//! What a connector offers when one agent can serve a whole channel
//! (`project/instrukt/spec/feature/company/channel-agent`): the channel's posts
//! as the provider shows them now, and word of what a later reading would not
//! show.
//!
//! Invariants:
//! - A connector lists; which posts are new, how many are given and in what
//!   order is the conversation core's to decide.
//! - Provider notices, private platform messages and voice transcript echoes
//!   are never listed.
//! - A listing the connector cannot read to its end is an error, never a
//!   shorter list: the core takes a post that is absent from one as removed.
use async_trait::async_trait;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::_values::{CapturedSource, ConnectorError, Earlier, OriginEvidence};

/// The company setting that lists the channels with one agent each, by the
/// provider's channel id.
pub const CHANNEL_AGENTS: &str = "channel_agents";

/// One post of a channel as the provider shows it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPost {
    pub id: String,
    /// The provider identity of whoever wrote it.
    pub author: String,
    /// Whether the connector's own account posted it.
    pub own: bool,
    pub origin: OriginEvidence,
    pub written_at: Timestamp,
    pub edited_at: Option<Timestamp>,
    /// The provider shows that it was removed and no longer has its text.
    pub removed: bool,
    /// The text as the provider holds it, before names are looked up.
    pub text: String,
    /// The names of the files it carries.
    pub files: Vec<String>,
    /// How many replies the thread under it has, and when the last was written.
    pub replies: u64,
    pub latest_reply: Option<Timestamp>,
}

/// Which posts at the top level of a channel to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopLevel<'a> {
    /// Every one written since this time.
    Since(Timestamp),
    /// The most recent ones, before the post with this id when one is named.
    Page {
        before: Option<&'a str>,
        limit: usize,
    },
}

/// Word that something changed in one thread of a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelNote {
    pub channel: String,
    /// The id of the post the thread started with, which can itself be what
    /// changed.
    pub thread: String,
    /// The post that was removed, when a removal is what changed.
    pub removed: Option<RemovedPost>,
}

/// What the provider still tells of a post when it reports its removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedPost {
    pub id: String,
    pub author: String,
    pub written_at: Timestamp,
}

/// Every post a thread has, the one it started with included, as a reconnect
/// scan found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadListing {
    pub channel: String,
    pub thread: String,
    pub posts: Vec<PostMark>,
}

/// One post of a [`ThreadListing`], without what it says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostMark {
    pub id: String,
    pub written_at: Timestamp,
    pub edited_at: Option<Timestamp>,
    pub removed: bool,
}

/// Reading a channel as a whole, where a connector can.
#[async_trait]
pub trait ChannelHistory: Send + Sync {
    /// How many messages of one place the agent is given at most.
    fn limit(&self) -> usize;
    /// The channel that `conversation`, a thread of it or the channel itself,
    /// lies in.
    fn channel_of<'a>(&self, conversation: &'a str) -> &'a str;
    /// The conversation of the thread under `root` in `channel`.
    fn thread_conversation(&self, channel: &str, root: &str) -> String;
    /// The posts at the top level of `channel`, newest first. A reply that was
    /// also sent to the channel belongs to its thread.
    async fn top_level(
        &self,
        channel: &str,
        which: TopLevel<'_>,
    ) -> Result<Vec<ChannelPost>, ConnectorError>;
    /// Every post of the thread under `root`, oldest first and `root` included.
    /// Empty when the provider no longer has the thread.
    async fn thread(&self, channel: &str, root: &str) -> Result<Vec<ChannelPost>, ConnectorError>;
    /// The addressed `text` of a message in `conversation` as the agent reads
    /// it, with the place's display facts and no earlier message.
    async fn addressed(
        &self,
        conversation: &str,
        text: &str,
    ) -> Result<CapturedSource, ConnectorError>;
    /// `posts` as the agent reads them, in the same order.
    async fn described(&self, posts: &[ChannelPost]) -> Vec<Earlier>;
}
