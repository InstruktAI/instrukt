//! The operations of a channel provider and of one company's connector, and
//! the host's side they call back into.
use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use tokio::sync::watch;

use crate::_declaration::{Declaration, Declared};
use crate::_values::{
    Admission, AnswerError, AnswerReceipt, Attachment, AttachmentFetchError, Captured,
    ConnectorError, DirectMessageError, DirectMessageReceipt, FetchedAttachment, Incoming, Limits,
    PermissionCheck, Place, PostOrigin, ReachableChannel, ReachableMember, ReadBackError,
    ReadBackPage, RefusalReason, ResolvedTarget, Status, TargetError, TargetSpec,
};

/// The host's side of [`Connector::listen`].
pub trait Inbox: Send + Sync {
    /// Retain an addressed message; returns once it is durably retained, so
    /// the connector acknowledges its provider only afterwards.
    fn retain(&self, incoming: Incoming) -> Result<(), ConnectorError>;
    /// The connection is up; an earlier unretained cause no longer holds.
    fn connected(&self);
    /// A message could not be retained and awaits the provider's retry.
    fn unretained(&self, cause: &str);
}

/// One company's channel, natively async on the shared Tokio runtime.
#[async_trait]
pub trait Connector: Send + Sync {
    /// Provider evidence required before the connection is allowed to serve.
    async fn check_permissions(&self) -> Result<PermissionCheck, ConnectorError> {
        Ok(PermissionCheck::Ready)
    }
    /// Fetch one attachment's bytes under `max_bytes`, refusing before reading
    /// past the bound.
    async fn fetch_attachment(
        &self,
        _conversation: &str,
        _message: &str,
        _attachment: &Attachment,
        _max_bytes: usize,
    ) -> Result<FetchedAttachment, AttachmentFetchError> {
        Err(AttachmentFetchError::NotPermitted)
    }
    /// What this channel allows.
    fn limits(&self) -> Limits;
    /// Hold the connection until it drops or `shutdown` signals `true` (or its
    /// sender closes), handing each addressed message to `inbox`. A kind whose
    /// messages are delivered to instrukt rather than received over a
    /// connection it holds returns at once.
    async fn listen(
        &self,
        inbox: Arc<dyn Inbox>,
        shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError>;
    /// Fetch one page of history from `from`, advancing in-memory via `position`.
    async fn read_back_page(
        &self,
        _from: Timestamp,
        _position: Option<String>,
    ) -> Result<ReadBackPage, ReadBackError> {
        Ok(ReadBackPage::default())
    }
    /// Whether `sender`, a provider identity, is one of the company's own.
    async fn admit(&self, sender: &str) -> Admission;
    /// The addressed message `message` of `conversation` as the agent reads
    /// it and the eligible earlier messages in its provider's context range.
    async fn capture(
        &self,
        conversation: &str,
        message: &str,
        text: &str,
    ) -> Result<Captured, ConnectorError>;
    /// Post one answer piece, optionally attaching opaque per-piece session
    /// authorship evidence, returning the provider's optional id and posting time.
    async fn answer(
        &self,
        conversation: &str,
        part: &str,
        origin: Option<&PostOrigin>,
    ) -> Result<AnswerReceipt, AnswerError>;
    /// Post the connector's fixed reply to someone who is not answered.
    async fn turn_away(
        &self,
        conversation: &str,
        reason: RefusalReason,
    ) -> Result<(), ConnectorError>;
    /// Make one bounded post of the connector's fixed unavailable notice,
    /// beginning with `member`'s mention. The caller records the attempt first.
    async fn unavailable_notice(
        &self,
        conversation: &str,
        member: &str,
    ) -> Result<(), ConnectorError>;
    /// Send a private direct message to `recipient` (a provider user identity) with `text`,
    /// such as an MCP sign-in link or outcome notice. The connector tags it private so it
    /// never accompanies any later message to the agent.
    async fn direct_message(
        &self,
        _recipient: &str,
        _text: &str,
    ) -> Result<DirectMessageReceipt, DirectMessageError> {
        Err(DirectMessageError::Final(
            "this connector does not support direct messages".into(),
        ))
    }
    /// Where the status for `message` of `conversation` sits.
    fn place(&self, conversation: &str, message: &str) -> Place;
    /// Show `state` at `place`, or clear what is shown there with `None`;
    /// best effort.
    async fn status(&self, place: &Place, state: Option<&Status>) -> Result<(), ConnectorError>;
    /// List full workspace members for this connector.
    async fn list_members(&self) -> Result<Vec<ReachableMember>, ConnectorError> {
        Err(ConnectorError::new(
            "this connector does not support listing members",
        ))
    }
    /// List reachable joined channels for this connector.
    async fn list_channels(&self) -> Result<Vec<ReachableChannel>, ConnectorError> {
        Err(ConnectorError::new(
            "this connector does not support listing channels",
        ))
    }
    /// Resolve a target address (`email`, `#channel`, or raw conversation id)
    /// to an opaque provider conversation destination within this connector.
    async fn resolve_target(&self, _spec: &TargetSpec) -> Result<ResolvedTarget, TargetError> {
        Err(TargetError::Provider(ConnectorError::new(
            "this connector does not support direct outreach",
        )))
    }
}

/// Resolves a `${NAME}` reference against the declaring company's secrets.
pub trait SecretResolver: Send + Sync {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError>;
}

/// One channel provider.
pub trait Kind: Send + Sync {
    /// The fields its `connectors.<kind>` entry takes.
    fn declaration(&self) -> &'static Declaration;
    /// One company's named connector, from what that company declared.
    fn open(
        &self,
        company: &str,
        connector: &str,
        declared: &Declared,
        secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError>;
}
