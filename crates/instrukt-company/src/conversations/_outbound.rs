//! Direct outbound company messaging (`instrukt company reply`,
//! `instrukt company targets`, `instrukt company message`) and shared
//! ordered-piece connector posting.
//!
//! Invariants:
//! - Strictly confined to the calling session's bound `(company, connector)`
//!   read via lock-free WAL `StateRead`, loading only that company's
//!   configuration and secrets (never unrelated companies/projects).
//! - Outbound connector I/O (`Connector::answer`, `Connector::list_targets`,
//!   `Connector::resolve_target`) executes directly outside any database lock
//!   or transaction (`sdlc/policy/state-storage`).
//! - `instrukt company reply` commits one short post-effect local settlement
//!   transaction to `state/instrukt.db` strictly after every piece is accepted
//!   by the connector, preserving `dispatch_command_id`, `observed_run_id`, and
//!   `turn_started_at` so mid-turn `speaker()` and `instrukt company status`
//!   remain active.
//! - `instrukt company message` performs zero `state/instrukt.db` writes and
//!   never acquires `state/writer.lock`.
use std::sync::Arc;
use std::time::Duration;

use instrukt_connector::{
    AnswerReceipt, Connector, ConnectorError, ReachableTargets, SecretResolver, TargetSpec,
};
use instrukt_core::config::{Configuration, SecretSource, SessionScope, resolve_secret_from};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use instrukt_outside::{Gate, Report};
use instrukt_runner::keyed;
use instrukt_runner::runtime::RuntimeAdapter;
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::BuildKind;
use crate::connector_host::declared_values;

use super::_relay::{settle_failed_messages, split};
use super::_speaker::{
    ConversationBinding, SpeakerError, conversation_binding, resolve_active_turn_within,
    validate_target_conversation,
};
use super::_store::remember_delivery_for;
use super::ConversationError;

/// Maximum wait budget for live turn correlation during `instrukt company reply`.
const REPLY_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(5);

/// Origin classification for an explicit reply.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReplyOrigin {
    AddressedTurn { message: String },
    DirectOrCrossConversation,
}

/// Summary of an explicit reply posted directly through the connector.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostedReply {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub turn: String,
    pub pieces: usize,
}

/// Summary of a direct outreach message posted directly through the connector.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostedOutreach {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub display: String,
    pub is_direct: bool,
    pub turn: String,
    pub pieces: usize,
}

/// Parameters for [`send_explicit_reply`].
pub struct ExplicitReply<'a> {
    pub home: &'a Home,
    pub caller: &'a SessionRef,
    pub adapter: &'a dyn RuntimeAdapter,
    pub builders: &'a [BuildKind],
    pub env_lookup: &'a dyn Fn(&str) -> Option<String>,
    pub requested_conversation: Option<&'a str>,
    pub text: &'a str,
    pub now: Timestamp,
}

struct CompanySecretResolver<'a> {
    home: &'a Home,
    company: ProjectSlug,
}

impl SecretResolver for CompanySecretResolver<'_> {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        resolve_secret_from(
            self.home,
            &SecretSource::Company(self.company.clone()),
            reference,
        )
        .map_err(|err| ConnectorError::new(err.to_string()))
    }
}

fn open_connector_for_binding(
    home: &Home,
    binding: &ConversationBinding,
    builders: &[BuildKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    now: Timestamp,
) -> Result<Box<dyn Connector>, ConversationError> {
    let cfg = Configuration::load_company(home, &binding.company)?;
    let declared = cfg
        .connectors()?
        .into_iter()
        .find(|declared| declared.key == binding.connector)
        .ok_or_else(|| {
            ConversationError::Refused(format!(
                "connector `{}` is no longer declared for company `{}`",
                binding.connector, binding.company
            ))
        })?;
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        Report::to(|_| {}),
    );
    let mut matching_kind = None;
    for build in builders {
        let kind = build(env_lookup, gate.clone())?;
        if kind.declaration().key == declared.kind {
            matching_kind = Some(kind);
            break;
        }
    }
    let kind = matching_kind.ok_or_else(|| {
        ConversationError::Refused(format!(
            "connector kind `{}` is not registered in this build",
            declared.kind
        ))
    })?;
    let secrets = CompanySecretResolver {
        home,
        company: binding.company.clone(),
    };
    let connector = kind.open(
        binding.company.as_str(),
        &binding.connector,
        &declared_values(&declared.entry),
        &secrets,
    )?;
    Ok(connector)
}

fn open_bound_connector(
    home: &Home,
    caller: &SessionRef,
    builders: &[BuildKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    now: Timestamp,
) -> Result<(ConversationBinding, Box<dyn Connector>), ConversationError> {
    let Some(binding) = conversation_binding(home, caller).map_err(StateError::from)? else {
        return Err(ConversationError::Refused(
            "this session is not bound to an active company conversation".into(),
        ));
    };
    let connector = open_connector_for_binding(home, &binding, builders, env_lookup, now)?;
    Ok((binding, connector))
}

fn resolve_reply_origin(
    home: &Home,
    caller: &SessionRef,
    binding: &ConversationBinding,
    target_conversation: &str,
    adapter: &dyn RuntimeAdapter,
) -> Result<ReplyOrigin, ConversationError> {
    match resolve_active_turn_within(home, caller, adapter, REPLY_OBSERVATION_TIMEOUT) {
        Ok(Some(active)) => {
            if binding.session_scope == SessionScope::Company
                && active.conversation != target_conversation
            {
                Ok(ReplyOrigin::DirectOrCrossConversation)
            } else {
                Ok(ReplyOrigin::AddressedTurn {
                    message: active.message,
                })
            }
        }
        Ok(None) => Ok(ReplyOrigin::DirectOrCrossConversation),
        Err(SpeakerError::NotRunning {
            presence: instrukt_runtime::Presence::Present,
            state: instrukt_runtime::SessionState::InputReady,
        }) => Ok(ReplyOrigin::DirectOrCrossConversation),
        Err(error) => Err(ConversationError::Refused(error.to_string())),
    }
}

/// Post ordered text pieces directly through `connector` outside any database
/// lock, returning each provider receipt in order or failing immediately if any
/// piece is refused.
pub(super) fn post_direct_pieces(
    connector: &dyn Connector,
    conversation: &str,
    parts: &[String],
    now: Timestamp,
) -> Result<Vec<AnswerReceipt>, ConversationError> {
    let mut receipts = Vec::with_capacity(parts.len());
    for part in parts {
        let mut receipt = instrukt_outside::runtime::block_on(connector.answer(conversation, part))
            .map_err(|err| ConversationError::Refused(err.to_string()))?
            .map_err(|err| ConversationError::Refused(err.cause))?;
        receipt.posted_at.get_or_insert(now);
        receipts.push(receipt);
    }
    Ok(receipts)
}

struct PostedSettlement<'a> {
    home: &'a Home,
    binding: &'a ConversationBinding,
    target: &'a str,
    reply_id: &'a str,
    origin: &'a ReplyOrigin,
    parts: &'a [String],
    receipts: &'a [AnswerReceipt],
    now: Timestamp,
}

fn record_posted_reply(settlement: PostedSettlement<'_>) -> Result<(), ConversationError> {
    let PostedSettlement {
        home,
        binding,
        target,
        reply_id,
        origin,
        parts,
        receipts,
        now,
    } = settlement;
    let source_message = match origin {
        ReplyOrigin::AddressedTurn { message } => Some(message.as_str()),
        ReplyOrigin::DirectOrCrossConversation => None,
    };
    let settled_at = receipts
        .last()
        .and_then(|receipt| receipt.posted_at)
        .unwrap_or(now)
        .to_string();
    RunnerState::new(home)
        .write::<_, StateError>(|tx| {
            let path = state::db_path(tx);
            let admission_position: i64 = if let Some(source_message) = source_message {
                tx.query_row(
                    "SELECT admission_position FROM conversation_messages
                     WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4",
                    params![
                        binding.company.as_str(),
                        binding.connector,
                        target,
                        source_message
                    ],
                    |r| r.get::<_, Option<i64>>(0),
                )
                .optional()
                .map_err(state::sql(&path))?
                .flatten()
            } else {
                None
            }
            .unwrap_or_else(|| {
                tx.query_row(
                    "SELECT coalesce(MAX(admission_position), 0) FROM conversation_messages
                     WHERE company=?1 AND connector=?2 AND conversation=?3",
                    params![binding.company.as_str(), binding.connector, target],
                    |r| r.get(0),
                )
                .unwrap_or(0)
            });

            for (piece, (part, receipt)) in parts.iter().zip(receipts.iter()).enumerate() {
                let posted_at = receipt.posted_at.unwrap_or(now).to_string();
                tx.execute(
                    "INSERT INTO conversation_answers(company,connector,conversation,turn,piece,text,posted_at,provider_post_id,admission_position,source_message)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                     ON CONFLICT DO NOTHING",
                    params![
                        binding.company.as_str(),
                        binding.connector,
                        target,
                        reply_id,
                        i64::try_from(piece).unwrap_or(i64::MAX),
                        part,
                        posted_at,
                        receipt.message_id,
                        admission_position,
                        source_message,
                    ],
                )
                .map_err(state::sql(&path))?;
            }

            if let Some(source_message) = source_message {
                remember_delivery_for(
                    tx,
                    binding.company.as_str(),
                    &binding.connector,
                    target,
                    source_message,
                )?;
                tx.execute(
                    "UPDATE conversation_messages
                     SET state='answered',
                         turn=coalesce(turn,?5),
                         turn_ended_at=coalesce(turn_ended_at,?6),
                         retry_at=NULL,
                         failure=NULL,
                         attempted_at=NULL,
                         dispatch_write_at=NULL,
                         send_unknown_at=NULL,
                         unavailable_since=NULL
                     WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4
                       AND superseded_at IS NULL
                       AND state IN ('pending','failed','sent','answered')",
                    params![
                        binding.company.as_str(),
                        binding.connector,
                        target,
                        source_message,
                        reply_id,
                        settled_at,
                    ],
                )
                .map_err(state::sql(&path))?;
                settle_failed_messages(tx, binding.company.as_str(), &binding.connector, target, now)?;
            }

            Ok(())
        })
        .map_err(|err| {
            ConversationError::Refused(format!(
                "reply posted to connector, but local settlement failed: {err}"
            ))
        })?;
    Ok(())
}

/// Send an explicit reply from an active company conversation session directly
/// through the bound connector, verbatim and split to the connector's declared
/// message character limit, then record short post-effect settlement in
/// `state/instrukt.db`.
pub fn send_explicit_reply(request: ExplicitReply<'_>) -> Result<PostedReply, ConversationError> {
    let ExplicitReply {
        home,
        caller,
        adapter,
        builders,
        env_lookup,
        requested_conversation,
        text,
        now,
    } = request;
    let Some(binding) = conversation_binding(home, caller).map_err(StateError::from)? else {
        return Err(ConversationError::Refused(
            "this session is not bound to an active company conversation".into(),
        ));
    };
    if text.trim().is_empty() {
        return Err(ConversationError::Refused(
            "reply text must not be empty".into(),
        ));
    }
    let target = validate_target_conversation(home, &binding, requested_conversation)?;
    let origin = resolve_reply_origin(home, caller, &binding, &target, adapter)?;
    let connector = open_connector_for_binding(home, &binding, builders, env_lookup, now)?;
    let parts = split(text, connector.limits().message_chars);
    if parts.is_empty() {
        return Err(ConversationError::Refused(
            "reply text must not be empty".into(),
        ));
    }
    let reply_id = format!("reply:{}", keyed::request_id()?);
    let receipts = post_direct_pieces(connector.as_ref(), &target, &parts, now)?;
    record_posted_reply(PostedSettlement {
        home,
        binding: &binding,
        target: &target,
        reply_id: &reply_id,
        origin: &origin,
        parts: &parts,
        receipts: &receipts,
        now,
    })?;
    Ok(PostedReply {
        company: binding.company.to_string(),
        connector: binding.connector,
        conversation: target,
        turn: reply_id,
        pieces: parts.len(),
    })
}

/// List reachable channels and full workspace members for the calling
/// session's bound `(company, connector)`.
pub fn list_targets(
    home: &Home,
    caller: &SessionRef,
    builders: &[BuildKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    now: Timestamp,
) -> Result<ReachableTargets, ConversationError> {
    let (_binding, connector) = open_bound_connector(home, caller, builders, env_lookup, now)?;
    let result = instrukt_outside::runtime::block_on(connector.list_targets())
        .map_err(|err| ConversationError::Refused(err.to_string()))?;
    Ok(result?)
}

/// Resolve `to` (`<email>`, `#<channel>`, or raw conversation id) within the
/// calling session's bound `(company, connector)` and post a verbatim outreach
/// message directly through the connector without writing to `state/instrukt.db`.
pub fn send_outreach(
    home: &Home,
    caller: &SessionRef,
    builders: &[BuildKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    to: &str,
    text: &str,
    now: Timestamp,
) -> Result<PostedOutreach, ConversationError> {
    if text.trim().is_empty() {
        return Err(ConversationError::Refused(
            "message text must not be empty".into(),
        ));
    }
    let spec = TargetSpec::parse(to).map_err(|err| ConversationError::Refused(err.to_string()))?;
    let (binding, connector) = open_bound_connector(home, caller, builders, env_lookup, now)?;
    let resolved = instrukt_outside::runtime::block_on(connector.resolve_target(&spec))
        .map_err(|err| ConversationError::Refused(err.to_string()))?
        .map_err(|err| ConversationError::Refused(err.to_string()))?;
    let parts = split(text, connector.limits().message_chars);
    if parts.is_empty() {
        return Err(ConversationError::Refused(
            "message text must not be empty".into(),
        ));
    }
    let outreach_id = format!("outreach:{}", keyed::request_id()?);
    let _receipts = post_direct_pieces(connector.as_ref(), &resolved.conversation, &parts, now)?;
    Ok(PostedOutreach {
        company: binding.company.to_string(),
        connector: binding.connector,
        conversation: resolved.conversation,
        display: resolved.display,
        is_direct: resolved.is_direct,
        turn: outreach_id,
        pieces: parts.len(),
    })
}
