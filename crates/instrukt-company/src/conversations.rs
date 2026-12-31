//! Conversations (`conversations` spec): a person addresses a company's
//! agent through a thin protocol connector that publishes onto the runner's
//! local NATS JetStream conversation stream (`INSTRUKT_CONVERSATIONS`); a
//! keyed-concurrency consumer delivers each addressed message as its own turn
//! into the one plain agent session bound to that conversation, and the agent
//! replies explicitly via `instrukt company reply` (and may optionally publish
//! short active-turn progress via `instrukt company status`).
//! Company inbound conversation traffic stays strictly isolated from general
//! event procedure subscriptions (`UC-CV5`).

mod _administration;
mod _attachments;
mod _availability;
mod _binding;
mod _channel;
mod _channel_read;
mod _channel_store;
mod _cold_history;
mod _context;
mod _customer_channel_store;
mod _customer_channels;
mod _delivery;
mod _delivery_identity;
mod _envelopes;
mod _ephemeral;
mod _handler;
mod _intake;
mod _members;
pub(crate) mod _outbound;
mod _ports;
mod _reactions;
mod _scheduled;
mod _scope;
mod _speaker;
mod _status;
mod _store;
mod _transcribe;
mod _turn_status;
mod _turns;
mod _visitor;
pub mod read_back;

pub mod envelopes {
    pub(crate) use super::_envelopes::control_field;
    pub use super::_envelopes::{
        ContextBody, ContextLine, MemberEnvelope, Span, context_body, member, segment,
    };
}

pub use _administration::{
    AdministrationThread, admit_administrators_access, hand_to_administration,
};
pub use _availability::{
    INTAKE_INTERVAL, NOTICE_AFTER, Notice, NoticeStep, Unfinished, effective_since, next_notice,
    notice_step, notices, unfinished,
};
pub(crate) use _binding::{
    current_push_registration, current_push_registration_from_home, provider_conversation,
};
pub use _channel_read::{ChannelPage, ReadChannelRequest, ReadMessage, read_channel};
pub(crate) use _channel_store::note_channel_change;
pub use _customer_channel_store::{CustomerRef, InvalidCustomerRef, RecordedChannel};
pub use _customer_channels::{
    ChannelRequest, ChannelSource, Colleague, CustomerChannelReport, InviteOutcome, InviteRequest,
    MissingColleague, ensure_customer_channel, forget_customer_channel,
    invite_to_customer_channels, recorded_customer_channels, show_customer_channel,
};
pub use _delivery::{FAILED_RETRY_DELAY, FAILED_RETRY_LIMIT, FAILED_RETRY_MAX_ATTEMPTS};
pub use _ephemeral::EphemeralTracker;
pub use _handler::{ConversationHandler, PublicVisitorHandlerArgs};
pub(crate) use _intake::retain_incoming;
pub use _intake::{
    InboundConversationMessage, VisitorTrigger, admitted_demand, demand, message_id,
};
pub(crate) use _members::record_member_joined;
pub use _outbound::{
    ExplicitReply, OutreachContext, OutreachRequest, OutreachTarget, PostedOutreach, PostedReply,
    SignInDirectMessageRequest, list_channels, list_members, send_explicit_reply, send_outreach,
    send_sign_in_direct_message, sign_in_recipient, split,
};
pub use _ports::{CompanyConversationIntake, Ports, conversation_intake};
pub use _reactions::{PlacedReaction, ReactionRequest, place_reaction};
pub use _scheduled::{
    CancelScheduledRequest, CancelledScheduledMessage, ScheduleOutreachRequest, ScheduledOutreach,
    cancel_scheduled_message, list_scheduled_messages, schedule_outreach,
};
pub use _scope::BindingScope;
pub use _speaker::{
    ConversationBinding, SpeakerError, conversation_assignment, conversation_binding, speaker,
    speaker_within,
};
pub use _status::{
    ConnectionState, ConnectorStatus, ConversationStatus, FailureStatus, Status, status, status_at,
};
pub use _store::{
    AttemptStatus, COMPANY_SCOPE_CONVERSATION, MAX_SETTLED_TURNS_PER_BINDING,
    SETTLED_TURN_RETENTION, company_key, key, prune_removed_connectors, prune_settled_turns,
};
pub use _turn_status::{
    MAX_STATUS_BYTES, StatusText, TURN_STATUS_SCHEMA_VERSION, TurnStatusFile, TurnStatusIdentity,
    TurnStatusSummary, read_turn_status, set_turn_status,
};
pub use _turns::{
    EDIT_AFTER_ACCEPTANCE, EDIT_NOT_LATEST, NOTICE, STANDARD_ERROR_REPLY, TURN_AWAY,
    TURN_AWAY_NOT_ADMIN, UNAVAILABLE, UNOBSERVED_SENT_GRACE, WORKING,
};
pub use _visitor::{
    DAILY_CAP_REACHED_NOTICE, HelpdeskReplyReceipt, HelpdeskReplyRequest, HelpdeskReplyTransport,
    ReadyVisitorPrerequisites, VERIFICATION_EMAIL_SENT_NOTICE, VERIFICATION_THROTTLED_NOTICE,
    VISITOR_UNAVAILABLE_NOTICE, VisitorRuntimeDeps, evaluate_visitor_prerequisites,
    send_helpdesk_reply,
};

use instrukt_core::config::ConfigError;
use instrukt_runner::runtime::RuntimeError;
use instrukt_runner::sessions::SessionsError;
use instrukt_runner::state::StateError;

/// The target every log statement here carries: the module path it logged
/// under before the company context became its own crate, so the same
/// settings select it.
const LOG_TARGET: &str = "instrukt_runner::conversations";

#[derive(Debug, thiserror::Error)]
pub enum ConversationError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    Sessions(#[from] SessionsError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Lock(#[from] instrukt_core::fsx::FsError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{}", .0.cause)]
    Connector(#[from] instrukt_connector::ConnectorError),
    #[error(transparent)]
    Index(#[from] instrukt_core::index::IndexError),
    #[error(
        "conversation: no published procedure declares the role `{role}`; a conversation starts once one does"
    )]
    NoProcedure { role: String },
    #[error("conversation: {0}")]
    Refused(String),
}

#[cfg(test)]
mod tests;
