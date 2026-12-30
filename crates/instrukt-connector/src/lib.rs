//! The connector interface of the company context
//! (`docs/project/spec/domain/company.md`): what a channel provider's
//! connector and the company's connector host exchange. It depends on nothing
//! of instrukt, so a connector builds against it alone.
//!
//! - [`Kind`] — one channel provider: its [`Declaration`] and the opening of
//!   one company's [`Connector`].
//! - [`Connector`] — one company's channel: what the connector contract of
//!   `docs/project/spec/feature/company/conversations.md` asks of it.
//! - [`Inbox`] — the host's side of [`Connector::listen`].
//! - [`Declaration`] and [`Declared`] — the fields a kind's `connectors.<kind>`
//!   entry takes, as data configuration validates against, and the values one
//!   company declared.
mod _channel_history;
mod _channels;
mod _connector;
mod _declaration;
mod _values;

pub use _channel_history::{
    CHANNEL_AGENTS, ChannelHistory, ChannelNote, ChannelPost, PostMark, RemovedPost, ThreadListing,
    TopLevel,
};
pub use _channels::{
    ALL_MEMBERS, Account, CUSTOMER_CHANNELS, ChannelConcern, ChannelCreation, ChannelFacts,
    ChannelProvisioning, ChannelRef, RefusedInvitation,
};
pub use _connector::{
    Connector, ContextSelector, Inbox, Kind, SecretResolver, select_from_candidates,
};
pub use _declaration::{
    Declaration, Declared, Field, IdentifierFormat, Rule, Transport, canonical_registration,
};
pub use _values::{
    Accompanying, Admission, AnswerDisposition, AnswerError, AnswerReceipt, Attachment,
    AttachmentFetchError, CONVERSATION_INGRESS_DEADLINE, CONVERSATION_INGRESS_MAX_BODY_BYTES,
    CONVERSATION_INGRESS_MAX_HEADER_VALUE_BYTES, CONVERSATION_INGRESS_MAX_HEADERS, CallMode,
    CapturedSource, Clock, ConnectorError, ContextDecision, ContextScope, ConversationDisplay,
    DEFAULT_CONTEXT_MESSAGES, DeliveryAdmission, DirectMessageError, DirectMessageReceipt, Earlier,
    EarlierCandidate, EarlierFact, Edit, FetchedAttachment, Incoming, IngressHttpRequest,
    IngressOutcome, IngressRoute, IngressSecrets, IngressVerifyError, Limits,
    MAX_REPLY_REFERENCE_BYTES, MessageAddress, OriginEvidence, OriginMalformed, PermissionCheck,
    Place, PostOrigin, REPLY_REFERENCE_VERSION, ReachableChannel, ReachableMember, ReactionReceipt,
    ReadBackError, ReadBackPage, RefusalReason, ReplyReferenceEnvelope, RequestContext,
    ResolvedTarget, ScheduledMessage, ScheduledReceipt, Sender, Status, TargetError, TargetKind,
    TargetSpec, VoiceTranscript,
};
