//! What a connector offers when it can create, join and fill channels, and the
//! facts it reads to judge who a channel is open to
//! (`project/instrukt/spec/feature/company/customer-channels`).
//!
//! Invariants:
//! - A fact the provider leaves open is a [`ChannelConcern::Undecided`], never
//!   an assumption that the channel is internal.
//! - A listing the connector cannot read to its end is an error, never a
//!   shorter list.
use async_trait::async_trait;

use crate::_values::{ConnectorError, ReachableMember};

/// The company setting that turns customer channels on for a connector and
/// says who is invited.
pub const CUSTOMER_CHANNELS: &str = "customer_channels";

/// The value of [`CUSTOMER_CHANNELS`] that stands for every full member.
pub const ALL_MEMBERS: &str = "members";

/// How a caller names one channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelRef<'a> {
    /// The provider's opaque channel id.
    Id(&'a str),
    /// The channel's present name, without a leading `#`.
    Name(&'a str),
}

/// Why a channel cannot serve as an internal company channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChannelConcern {
    #[error("it is archived; a person has to restore it")]
    Archived,
    #[error("it is private")]
    Private,
    #[error("it is the workspace's general channel")]
    General,
    #[error("it is shared with another organization")]
    SharedOutside,
    #[error("sharing it with another organization is pending")]
    SharingPending,
    #[error("it is shared with another workspace")]
    SharedWorkspaces,
    #[error("it belongs to another workspace")]
    OtherWorkspace,
    #[error("the provider does not say {0}")]
    Undecided(&'static str),
}

/// One channel as the provider shows it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelFacts {
    pub id: String,
    /// The channel's present address, such as `#acme`.
    pub address: String,
    /// The workspace the connector is installed in.
    pub workspace: String,
    /// Whether the connector's own account is in the channel.
    pub joined: bool,
    /// Whether the connector's own account created the channel.
    pub created_here: bool,
    /// Every reason the channel cannot be used; empty when it is established
    /// to be an internal, public channel of `workspace`.
    pub concerns: Vec<ChannelConcern>,
}

/// What came of asking for a new channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelCreation {
    Created {
        id: String,
        workspace: String,
    },
    /// A channel already has the name, one the connector may not see included.
    NameTaken,
}

/// How an account of the workspace's directory counts as a channel's reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Account {
    /// A full member, whom the connector would answer.
    Member(ReachableMember),
    /// A guest, or a person the directory does not show to be the company's own.
    Outsider { id: String, name: String },
    /// An app, or a deactivated account: no person reads through it.
    NoReader { id: String },
}

impl Account {
    pub fn id(&self) -> &str {
        match self {
            Self::Member(member) => &member.id,
            Self::Outsider { id, .. } | Self::NoReader { id } => id,
        }
    }
}

/// A person the provider did not invite, with its reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedInvitation {
    pub member: String,
    pub cause: String,
}

/// Creating, joining and filling the channels of one company's workspace.
#[async_trait]
pub trait ChannelProvisioning: Send + Sync {
    /// The channel as the provider shows it now; `None` when it shows the
    /// connector no such channel.
    async fn channel(
        &self,
        channel: ChannelRef<'_>,
    ) -> Result<Option<ChannelFacts>, ConnectorError>;
    /// Create a public channel called `name`.
    async fn create_channel(&self, name: &str) -> Result<ChannelCreation, ConnectorError>;
    /// Enter the public channel `id`; no error when already in it.
    async fn join_channel(&self, id: &str) -> Result<(), ConnectorError>;
    /// Every account of the workspace, read to the end.
    async fn directory(&self) -> Result<Vec<Account>, ConnectorError>;
    /// The account ids in the channel `id`, read to the end.
    async fn readers(&self, id: &str) -> Result<Vec<String>, ConnectorError>;
    /// Invite `members` to the channel `id`, going on when some are refused.
    /// An error is a failure of the invitation as a whole, never of one person.
    /// Who is in afterwards is what [`ChannelProvisioning::readers`] says.
    async fn invite(
        &self,
        id: &str,
        members: &[String],
    ) -> Result<Vec<RefusedInvitation>, ConnectorError>;
}
