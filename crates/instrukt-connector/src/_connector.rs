//! The operations of a channel provider and of one company's connector, and
//! the host's side they call back into.
use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use tokio::sync::watch;

use crate::_channel_history::{ChannelHistory, ChannelNote};
use crate::_channels::ChannelProvisioning;
use crate::_declaration::{Declaration, Declared};
use crate::_values::{
    Admission, AnswerError, AnswerReceipt, Attachment, AttachmentFetchError, CapturedSource,
    ConnectorError, ContextDecision, DeliveryAdmission, DirectMessageError, DirectMessageReceipt,
    Earlier, EarlierCandidate, EarlierFact, FetchedAttachment, Incoming, IngressHttpRequest,
    IngressOutcome, IngressRoute, IngressSecrets, IngressVerifyError, Limits, MessageAddress,
    PermissionCheck, Place, PostOrigin, ReachableChannel, ReachableMember, ReactionReceipt,
    ReadBackError, ReadBackPage, RequestContext, ResolvedTarget, ScheduledMessage,
    ScheduledReceipt, TargetError, TargetSpec, VoiceTranscript,
};

/// Core-owned context selection sink driven newest-first by
/// [`Connector::capture`]. Keeps pagination and lazy enrichment inside the
/// connector while keeping window boundaries, count, ordering, and omission
/// exclusively in the conversation core.
pub trait ContextSelector: Send {
    /// Declare the connector's maximum number of earlier messages for this capture.
    fn set_limit(&mut self, limit: usize);
    /// Offer one earlier message strictly before the addressed trigger, newest first.
    fn consider(&mut self, fact: &EarlierFact<'_>) -> ContextDecision;
}

/// Drive `selector` newest-first over a finite sequence of candidates, returning
/// the accepted [`Earlier`] messages still in newest-first order.
pub fn select_from_candidates(
    selector: &mut dyn ContextSelector,
    limit: usize,
    candidates_newest_first: impl IntoIterator<Item = EarlierCandidate>,
) -> Vec<Earlier> {
    selector.set_limit(limit);
    let mut selected = Vec::new();
    for candidate in candidates_newest_first {
        match selector.consider(&candidate.fact()) {
            ContextDecision::Take => selected.push(candidate.message),
            ContextDecision::Skip => {}
            ContextDecision::Stop => break,
        }
    }
    selected
}

/// The host's side of [`Connector::listen`].
pub trait Inbox: Send + Sync {
    /// Retain an addressed message; returns once it is durably retained, so
    /// the connector acknowledges its provider only afterwards.
    fn retain(&self, incoming: Incoming) -> Result<(), ConnectorError>;
    /// Retain a message pulled from a provider-side pending queue (such as
    /// Telegram `getUpdates`). The host applies its answering bound before
    /// publishing: messages older than the bound are surfaced to the operator
    /// without being answered and return `Ok(())` so the connector can advance
    /// past them. Defaults to [`Self::retain`].
    fn retain_pending(&self, incoming: Incoming) -> Result<(), ConnectorError> {
        self.retain(incoming)
    }
    /// Record that `member`, a provider user identity that is one of the
    /// company's own, joined; returns once that is durably recorded, so the
    /// connector acknowledges its provider only afterwards. The same member
    /// may be reported again.
    fn member_joined(&self, member: &str) -> Result<(), ConnectorError>;
    /// Record that something changed in a channel with one agent; returns once
    /// that is durably recorded, so the connector acknowledges its provider only
    /// afterwards. The same change may be reported again.
    fn channel_changed(&self, _note: ChannelNote) -> Result<(), ConnectorError> {
        Ok(())
    }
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
        _context: RequestContext<'_>,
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
    /// Evaluate `sender` for inbound conversation delivery, also returning the
    /// unaltered profile display name (without ID or email fallbacks) when
    /// available for voice transcript echoes. Defaults to delegating to
    /// [`Self::admit`] with `speaker_display_name: None`.
    async fn admit_for_delivery(&self, sender: &str) -> DeliveryAdmission {
        DeliveryAdmission {
            admission: self.admit(sender).await,
            speaker_display_name: None,
        }
    }
    /// Whether this connector posts platform voice transcript echoes before
    /// the agent's turn starts.
    fn supports_voice_transcript(&self) -> bool {
        false
    }
    /// Post verbatim voice transcript(s) into `conversation` before the
    /// agent's turn starts, formatted with the connector's native rich-text
    /// bold name + quote structure and marked so later conversation context
    /// excludes it.
    async fn post_voice_transcript(
        &self,
        _conversation: &str,
        _transcript: VoiceTranscript<'_>,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Err(ConnectorError::new(
            "this connector does not support voice transcript echoes",
        ))
    }
    /// Read `message` of `conversation` as the agent reads it and feed earlier
    /// non-notice, non-private messages strictly before `message` newest-first
    /// into `selector`, enriching and returning only the accepted records.
    async fn capture(
        &self,
        conversation: &str,
        message: &str,
        text: &str,
        context: RequestContext<'_>,
        selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError>;
    /// Post one answer piece, optionally attaching opaque per-piece session
    /// authorship evidence, returning the provider's optional id and posting time.
    async fn answer(
        &self,
        conversation: &str,
        part: &str,
        origin: Option<&PostOrigin>,
        context: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError>;
    /// Whether `message` is established as the latest message a person had
    /// written in `conversation` when it was edited at `edited_at`. `false`
    /// also when the access already granted never covers the question. An error
    /// names why the reads did not answer it; only one with a wait is worth
    /// asking again.
    async fn latest_when_edited(
        &self,
        _conversation: &str,
        _message: &str,
        _edited_at: Timestamp,
        _context: RequestContext<'_>,
    ) -> Result<bool, ConnectorError> {
        Ok(false)
    }
    /// Post the core-supplied fixed `text` that answers a message without the
    /// agent: a refusal, or the reply to an edit that is not taken up.
    async fn turn_away(
        &self,
        conversation: &str,
        text: &str,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError>;
    /// Make one bounded post of the core-supplied unavailable notice `text`,
    /// beginning with `member`'s provider mention. The caller records the attempt first.
    async fn unavailable_notice(
        &self,
        conversation: &str,
        member: &str,
        text: &str,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError>;
    /// Send a private direct message to `recipient` (a provider user identity) with `text`,
    /// such as an MCP sign-in link or outcome notice. The connector tags it private so it
    /// never accompanies any later message to the agent. A `context` with a reply
    /// reference names the personal conversation to use, which must be the
    /// recipient's; without one the connector finds or opens it.
    async fn direct_message(
        &self,
        _recipient: &str,
        _text: &str,
        _context: RequestContext<'_>,
    ) -> Result<DirectMessageReceipt, DirectMessageError> {
        Err(DirectMessageError::Final(
            "this connector does not support direct messages".into(),
        ))
    }
    /// Where the status for `message` of `conversation` sits.
    fn place(&self, conversation: &str, message: &str) -> Place;
    /// Show `text` at `place`, or clear what is shown there with `None`;
    /// best effort.
    async fn status(
        &self,
        place: &Place,
        text: Option<&str>,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError>;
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
    /// Creating, joining and filling channels, where this connector can.
    fn channel_provisioning(&self) -> Option<&dyn ChannelProvisioning> {
        None
    }
    /// Reading a channel as a whole, where this connector can.
    fn channel_history(&self) -> Option<&dyn ChannelHistory> {
        None
    }
    /// Resolve a target address (`email`, `#channel`, or raw conversation id)
    /// to an opaque provider conversation destination within this connector.
    /// `context` carries the connector's current registration and, for a raw
    /// conversation id, the verified reply reference the host holds for it.
    /// A connector that resolves a member can start a conversation with them:
    /// what it posts there with [`Connector::answer`], marker included, it also
    /// offers as an earlier message when the member writes back.
    async fn resolve_target(
        &self,
        _spec: &TargetSpec,
        _context: RequestContext<'_>,
    ) -> Result<ResolvedTarget, TargetError> {
        Err(TargetError::Provider(ConnectorError::new(
            "this connector does not support direct outreach",
        )))
    }
    /// Confirm that an existing reply destination still stands for an
    /// unattended or cross-conversation reply without replacing the caller's
    /// verified reply reference or changing native reply rendering.
    /// Connectors without live target verification leave this as a no-op.
    async fn confirm_reply_destination(
        &self,
        _conversation: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), TargetError> {
        Ok(())
    }
    /// Whether anything has been written in the direct conversation between
    /// `recipient`, a resolved member's provider identity, and this app. An
    /// error means the connector cannot tell.
    async fn direct_conversation_begun(&self, _recipient: &str) -> Result<bool, ConnectorError> {
        Err(ConnectorError::new(
            "this connector cannot tell whether a direct conversation has begun",
        ))
    }
    /// Whether this connector supports native scheduled chat messages.
    fn supports_scheduled_messages(&self) -> bool {
        false
    }
    /// Schedule one message for future delivery at `post_at` directly on the
    /// provider without local queuing or outbox persistence.
    async fn schedule_message(
        &self,
        _conversation: &str,
        _text: &str,
        _post_at: Timestamp,
    ) -> Result<ScheduledReceipt, ConnectorError> {
        Err(ConnectorError::new(
            "this connector does not support scheduled messages",
        ))
    }
    /// List pending scheduled messages created by this connector, optionally
    /// filtered to a resolved target.
    async fn list_scheduled_messages(
        &self,
        _target: Option<&ResolvedTarget>,
    ) -> Result<Vec<ScheduledMessage>, ConnectorError> {
        Err(ConnectorError::new(
            "this connector does not support scheduled messages",
        ))
    }
    /// Cancel a pending scheduled message by provider identifier, using
    /// `conversation` directly when given or locating it on the provider when
    /// omitted; returns the cancelled destination conversation identifier.
    async fn cancel_scheduled_message(
        &self,
        _id: &str,
        _conversation: Option<&str>,
    ) -> Result<String, ConnectorError> {
        Err(ConnectorError::new(
            "this connector does not support scheduled messages",
        ))
    }
    /// The one message the provider's `link` names, read from the link alone.
    fn linked_message(&self, _link: &str) -> Result<MessageAddress, ConnectorError> {
        Err(ConnectorError::new(
            "this connector does not support reactions",
        ))
    }
    /// Place `reaction`, or the connector's check mark when none is named, on
    /// exactly `message`, as this connector's account. `context` is that of
    /// [`Connector::resolve_target`] for the message's conversation. An answer
    /// means the provider confirmed the reaction, new or already there; anything
    /// else is an error.
    async fn react(
        &self,
        _message: &MessageAddress,
        _reaction: Option<&str>,
        _context: RequestContext<'_>,
    ) -> Result<ReactionReceipt, ConnectorError> {
        Err(ConnectorError::new(
            "this connector does not support reactions",
        ))
    }
}

/// Resolves a `${NAME}` reference against the declaring company's secrets.
pub trait SecretResolver: Send + Sync {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError>;
}

/// One channel provider.
#[async_trait]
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
    /// Verify and translate one inbound push HTTP request using the public
    /// [`IngressRoute`] identity and any narrow declared [`IngressSecrets`]
    /// (never posting credentials).
    async fn verify_ingress(
        &self,
        _route: IngressRoute<'_>,
        _secrets: &IngressSecrets,
        _request: IngressHttpRequest<'_>,
    ) -> Result<IngressOutcome, IngressVerifyError> {
        Err(IngressVerifyError::Malformed(
            "this connector kind does not accept HTTP ingress".into(),
        ))
    }
}
