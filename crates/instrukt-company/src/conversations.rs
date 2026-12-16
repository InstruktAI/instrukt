//! Conversations (`conversations` spec): a person addresses a company's
//! agent through a thin protocol connector that publishes onto the runner's
//! local NATS JetStream conversation stream (`INSTRUKT_CONVERSATIONS`); a
//! keyed-concurrency consumer delivers each addressed message as its own turn
//! into the one plain agent session bound to that conversation, and the agent
//! replies explicitly via `instrukt company reply` (and may optionally publish
//! short active-turn progress via `instrukt company status`).
//! Company inbound conversation traffic stays strictly isolated from general
//! event procedure subscriptions (`UC-CV5`).

mod _attachments;
mod _availability;
mod _binding;
mod _cold_history;
mod _context;
mod _delivery;
mod _delivery_identity;
mod _envelopes;
mod _ephemeral;
mod _handler;
mod _intake;
mod _migration;
mod _outbound;
mod _ports;
mod _speaker;
mod _status;
mod _store;
mod _transcribe;
mod _turn_status;
mod _turns;
pub mod read_back;

pub mod envelopes {
    pub(crate) use super::_envelopes::control_field;
    pub use super::_envelopes::{
        ContextBody, ContextLine, MemberEnvelope, Span, context_body, member, segment,
    };
}

pub use _attachments::{
    NotDeliveredCause, PreparedAttachment, compose_member_body, prepare_attachments, turn_files,
};
pub use _availability::{
    INTAKE_INTERVAL, NOTICE_AFTER, Notice, NoticeStep, Unfinished, effective_since, notice_step,
    notices, unfinished,
};
pub use _binding::{
    company_owned_turns_sql, current_push_registration, current_push_registration_from_home,
    provider_conversation, resolve_persisted_reply_reference, resolve_personal_reply_reference,
    storage_conversation, verify_binding_registration,
};
pub use _delivery::{FAILED_RETRY_DELAY, FAILED_RETRY_LIMIT, FAILED_RETRY_MAX_ATTEMPTS};
pub use _ephemeral::EphemeralTracker;
pub use _intake::{
    InboundConversationMessage, admitted_demand, demand, message_id, retain_incoming,
};
pub use _migration::company_migration;
pub use _outbound::{
    ExplicitReply, OutreachRequest, PostedOutreach, PostedReply, list_channels, list_members,
    send_explicit_reply, send_outreach, split,
};
pub use _ports::{CompanyConversationIntake, Ports, conversation_intake};
pub use _speaker::{
    ConversationBinding, SpeakerError, conversation_assignment, conversation_binding, speaker,
    speaker_within, validate_target_conversation,
};
pub use _status::{
    ConnectionState, ConnectorStatus, ConversationStatus, FailureStatus, Status, connector_state,
    status, status_at,
};
pub use _store::{
    AttemptStatus, COMPANY_SCOPE_CONVERSATION, DispatchedTurn, MAX_SETTLED_TURNS_PER_BINDING,
    SETTLED_TURN_RETENTION, TurnKey, company_key, ensure_binding, key, load_turn, mark_settled,
    prune_removed_connectors, prune_settled_turns, record_dispatched, record_waiting_failure,
    set_binding_session,
};
pub use _transcribe::{AudioInput, TranscribeError, Transcriber};
pub use _turn_status::{
    MAX_STATUS_BYTES, StatusText, TURN_STATUS_SCHEMA_VERSION, TurnStatusFile, TurnStatusIdentity,
    TurnStatusSummary, read_turn_status, set_turn_status,
};
pub use _turns::{
    NOTICE, STANDARD_ERROR_REPLY, TURN_AWAY, TURN_AWAY_NOT_ADMIN, UNAVAILABLE,
    UNOBSERVED_SENT_GRACE, WORKING,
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
