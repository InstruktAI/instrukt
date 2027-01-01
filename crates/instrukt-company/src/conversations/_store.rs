//! Minimal restart-surviving conversation store in `state/instrukt.db`
//! (`connected_conversations`, `conversation_turns`, and `connector_watermarks`).
use instrukt_connector::CHANNEL_AGENTS;
use instrukt_core::config::{ConfigError, SessionScope, company_homes};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
use instrukt_core::state_db::rusqlite::{OptionalExtension, Params, Transaction, params};
use instrukt_runner::interfaces::RoleSession;
use instrukt_runner::keyed;
use instrukt_runner::standing::BindingHome;
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::{SignedDuration, Timestamp};

use crate::connector_host::declared_values;

use super::_binding::{
    company_scope_conversation, company_sentinel_for_storage_conversation, semantic_company_key,
};
use super::_channel_store::{Offer, offer_within, settle_within};
use super::_intake::default_binding_title;
use super::_scope::BindingScope;
use super::{ConversationError, LOG_TARGET};

/// Lifecycle state of one addressed turn attempt in `conversation_turns`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptStatus {
    Dispatched,
    RetryPending,
    Settled,
}

impl AttemptStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dispatched => "dispatched",
            Self::RetryPending => "retry_pending",
            Self::Settled => "settled",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Dispatched, Self::RetryPending, Self::Settled]
            .into_iter()
            .find(|status| status.as_str() == text)
    }
}

/// The binding conversation column value for a `session_scope: company` connector.
pub const COMPANY_SCOPE_CONVERSATION: &str = "";

/// Settled `conversation_turns` retention age (`state-database` spec).
pub const SETTLED_TURN_RETENTION: SignedDuration = SignedDuration::from_hours(30 * 24);
/// Maximum settled `conversation_turns` retained per binding (`state-database` spec).
pub const MAX_SETTLED_TURNS_PER_BINDING: i64 = 1000;
const PRUNE_BATCH_LIMIT: i64 = 100;

/// The semantic start key of a conversation's session (`session_scope: conversation`).
pub fn key(company: &ProjectSlug, connector: &str, conversation: &str) -> String {
    format!(
        "instrukt:conversation:{}:{connector}:{}",
        keyed::encode(company.as_str()),
        keyed::encode(conversation)
    )
}

/// The semantic start key of a company-scoped connector's shared standing session.
pub fn company_key(company: &ProjectSlug, connector: &str) -> String {
    format!(
        "instrukt:conversation:{}:{connector}",
        keyed::encode(company.as_str())
    )
}

pub(super) fn micros(at: Timestamp) -> i64 {
    at.as_microsecond()
}

#[derive(Debug, Clone)]
pub(super) struct Conversation {
    pub(super) company: ProjectSlug,
    pub(super) connector: String,
    pub(super) conversation: String,
    pub(super) semantic_key: String,
    pub(super) request: Option<String>,
    pub(super) session: Option<SessionRef>,
    pub(super) role: RoleName,
    pub(super) session_scope: BindingScope,
}

impl Conversation {
    /// The channel this binding's session serves as its one agent.
    pub(super) fn channel(&self) -> Option<&str> {
        (self.session_scope == BindingScope::Channel).then_some(self.conversation.as_str())
    }
}

#[derive(Debug, Clone)]
pub(super) struct TurnKey<'a> {
    pub(super) company: &'a ProjectSlug,
    pub(super) connector: &'a str,
    pub(super) conversation: &'a str,
    pub(super) message: &'a str,
}

#[derive(Debug, Clone)]
pub(super) struct TurnRecord {
    pub(super) sender_name: Option<String>,
    pub(super) sender_email: Option<String>,
    pub(super) sender_is_admin: bool,
    pub(super) attempt_status: AttemptStatus,
    pub(super) dispatch_command_id: Option<String>,
    pub(super) observed_run_id: Option<String>,
    pub(super) boundary: Option<String>,
    pub(super) voice_echo_attempted_at: Option<Timestamp>,
    pub(super) replied_at: Option<Timestamp>,
    /// The edit whose text this turn carries; `None` for the message as first
    /// written.
    pub(super) edited_at: Option<Timestamp>,
    /// When the one fixed reply to an edit of this message was made.
    pub(super) edit_feedback_at: Option<Timestamp>,
    /// The channel whose one agent the turn was dispatched to.
    pub(super) channel: Option<String>,
    pub(super) updated_at: Timestamp,
}

pub(super) struct DispatchedTurn<'a> {
    pub(super) key: TurnKey<'a>,
    pub(super) sender: &'a str,
    pub(super) sender_name: &'a str,
    pub(super) sender_email: Option<&'a str>,
    pub(super) sender_is_admin: bool,
    pub(super) is_direct: bool,
    pub(super) dispatch_command_id: Option<&'a str>,
    pub(super) boundary: &'a str,
    pub(super) packet_ref: Option<&'a str>,
    pub(super) reply_reference: Option<&'a str>,
    /// The channel whose one agent receives it.
    pub(super) channel: Option<&'a str>,
    /// What it gives that agent of its channel.
    pub(super) gives: Option<&'a str>,
    pub(super) now: Timestamp,
}

#[derive(Debug, Clone)]
pub(super) struct WatermarkRecord {
    pub(super) watermark_us: Option<i64>,
}

fn exec(state: &RunnerState, sql: &str, values: impl Params) -> Result<usize, StateError> {
    state.write(|tx| {
        tx.execute(sql, values)
            .map_err(state::sql(&state::db_path(tx)))
    })
}

fn stamp(at: Timestamp) -> String {
    format!("{at:.9}")
}

const CONVERSATION_COLUMNS: &str =
    "company,connector,conversation,semantic_key,request,session,role,session_scope";

struct RawConversationRow {
    company: String,
    connector: String,
    conversation: String,
    semantic_key: String,
    request: Option<String>,
    session: Option<String>,
    role: String,
    session_scope: String,
}

pub(super) fn conversations(
    state: &RunnerState,
    restriction: &str,
    values: impl Params,
) -> Result<Vec<Conversation>, ConversationError> {
    let sql = format!(
        "SELECT {CONVERSATION_COLUMNS} FROM connected_conversations {restriction} ORDER BY rowid"
    );
    let rows = state
        .read(|conn, path| {
            let mut q = conn.prepare(&sql).map_err(state::sql(path))?;
            q.query_map(values, |r| {
                Ok(RawConversationRow {
                    company: r.get(0)?,
                    connector: r.get(1)?,
                    conversation: r.get(2)?,
                    semantic_key: r.get(3)?,
                    request: r.get(4)?,
                    session: r.get(5)?,
                    role: r.get(6)?,
                    session_scope: r.get(7)?,
                })
            })
            .map_err(state::sql(path))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(state::sql(path))
        })?
        .unwrap_or_default();
    rows.into_iter()
        .map(|raw| {
            Ok(Conversation {
                company: ProjectSlug::parse(&raw.company)
                    .map_err(|e| ConversationError::Refused(e.to_string()))?,
                connector: raw.connector,
                conversation: raw.conversation,
                semantic_key: raw.semantic_key,
                request: raw.request,
                session: raw
                    .session
                    .map(|s| SessionRef::parse(&s))
                    .transpose()
                    .map_err(|e| ConversationError::Refused(e.to_string()))?,
                role: RoleName::parse(&raw.role)
                    .map_err(|e| ConversationError::Refused(e.to_string()))?,
                session_scope: BindingScope::parse(&raw.session_scope).ok_or_else(|| {
                    ConversationError::Refused(format!(
                        "unknown session_scope `{}`",
                        raw.session_scope
                    ))
                })?,
            })
        })
        .collect()
}

/// Each session a conversation is bound to, once, with its connector's role.
pub(super) fn role_sessions(state: &RunnerState) -> Result<Vec<RoleSession>, ConversationError> {
    let mut seen = std::collections::BTreeSet::new();
    Ok(conversations(state, "WHERE session IS NOT NULL", [])?
        .into_iter()
        .filter_map(|c| {
            Some(RoleSession {
                session: c.session.filter(|session| seen.insert(session.clone()))?,
                role: c.role,
                home: BindingHome::Company(c.company),
            })
        })
        .collect())
}

pub(super) fn owns_session(state: &RunnerState, session: &SessionRef) -> Result<bool, StateError> {
    let owned = state.read(|conn, path| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM connected_conversations WHERE session = ?1)",
            [session.to_string()],
            |row| row.get(0),
        )
        .map_err(state::sql(path))
    })?;
    Ok(owned.unwrap_or(false))
}

pub(super) fn reread(
    state: &RunnerState,
    c: &Conversation,
) -> Result<Option<Conversation>, ConversationError> {
    Ok(conversations(
        state,
        "WHERE company=?1 AND connector=?2 AND conversation=?3",
        params![c.company.as_str(), c.connector, c.conversation],
    )?
    .pop())
}

/// Resolve the semantic binding key for `(company, connector, conversation)`,
/// preserving disjoint ownership across `session_scope` transitions and
/// push-registration boundaries. A company-scoped binding owns a conversation
/// once a turn of it was dispatched (`boundary`); a message that still waits,
/// or an edit that was not taken up, binds nothing.
pub(super) fn binding_key_for(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    storage_conversation: &str,
    registration: Option<&str>,
    configured_scope: SessionScope,
) -> Result<String, StateError> {
    let company_sentinel = match registration {
        Some(reg) => company_scope_conversation(Some(reg)),
        None => company_sentinel_for_storage_conversation(storage_conversation),
    };
    let existing = state
        .read(|conn, path| {
            let conv_owned: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM connected_conversations WHERE company=?1 AND connector=?2 AND conversation=?3 AND session_scope='conversation')",
                    params![company.as_str(), connector, storage_conversation],
                    |row| row.get(0),
                )
                .map_err(state::sql(path))?;
            if conv_owned {
                return Ok(Some(SessionScope::Conversation));
            }
            let comp_owned: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM connected_conversations WHERE company=?1 AND connector=?2 AND conversation=?3 AND session_scope='company') AND EXISTS(SELECT 1 FROM conversation_turns WHERE company=?1 AND connector=?2 AND conversation=?4 AND boundary IS NOT NULL AND channel IS NULL)",
                    params![company.as_str(), connector, company_sentinel, storage_conversation],
                    |row| row.get(0),
                )
                .map_err(state::sql(path))?;
            Ok(comp_owned.then_some(SessionScope::Company))
        })?
        .flatten();
    Ok(match existing.unwrap_or(configured_scope) {
        SessionScope::Conversation => key(company, connector, storage_conversation),
        SessionScope::Company => semantic_company_key(company, connector, registration),
    })
}

/// Ensure the `connected_conversations` binding row exists, preserving disjoint
/// binding ownership across `session_scope` transitions and push-registration
/// namespaces.
pub(super) fn ensure_binding(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    storage_conversation: &str,
    registration: Option<&str>,
    role: &RoleName,
    session_scope: SessionScope,
) -> Result<Conversation, ConversationError> {
    let company_sentinel = company_scope_conversation(registration);
    let binding_conv = state.write::<_, StateError>(|tx| {
        let path = state::db_path(tx);
        match session_scope {
            SessionScope::Company => {
                let owned: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM connected_conversations WHERE company=?1 AND connector=?2 AND conversation=?3 AND session_scope='conversation')",
                        params![company.as_str(), connector, storage_conversation],
                        |row| row.get(0),
                    )
                    .map_err(state::sql(&path))?;
                if owned {
                    return Ok(storage_conversation.to_owned());
                }
                let semantic = semantic_company_key(company, connector, registration);
                tx.execute(
                    "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,role,session_scope) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT DO NOTHING",
                    params![company.as_str(), connector, company_sentinel, semantic, role.as_str(), SessionScope::Company.as_str()],
                ).map_err(state::sql(&path))?;
                Ok(company_sentinel)
            }
            SessionScope::Conversation => {
                let owned: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM connected_conversations WHERE company=?1 AND connector=?2 AND conversation=?3 AND session_scope='company') AND EXISTS(SELECT 1 FROM conversation_turns WHERE company=?1 AND connector=?2 AND conversation=?4 AND boundary IS NOT NULL AND channel IS NULL) AND NOT EXISTS(SELECT 1 FROM connected_conversations WHERE company=?1 AND connector=?2 AND conversation=?4 AND session_scope='conversation')",
                        params![company.as_str(), connector, company_sentinel, storage_conversation],
                        |row| row.get(0),
                    )
                    .map_err(state::sql(&path))?;
                if owned {
                    return Ok(company_sentinel);
                }
                let semantic = key(company, connector, storage_conversation);
                tx.execute(
                    "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,role,session_scope) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT DO NOTHING",
                    params![company.as_str(), connector, storage_conversation, semantic, role.as_str(), SessionScope::Conversation.as_str()],
                ).map_err(state::sql(&path))?;
                Ok(storage_conversation.to_owned())
            }
        }
    })?;
    conversations(
        state,
        "WHERE company=?1 AND connector=?2 AND conversation=?3",
        params![company.as_str(), connector, binding_conv],
    )?
    .pop()
    .ok_or_else(|| ConversationError::Refused("conversation binding disappeared".into()))
}

/// Ensure the binding of the one agent that serves all of `channel`.
pub(super) fn ensure_channel_binding(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    channel: &str,
    role: &RoleName,
) -> Result<Conversation, ConversationError> {
    exec(
        state,
        "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,role,session_scope) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT DO NOTHING",
        params![
            company.as_str(),
            connector,
            channel,
            key(company, connector, channel),
            role.as_str(),
            BindingScope::Channel.as_str()
        ],
    )?;
    conversations(
        state,
        "WHERE company=?1 AND connector=?2 AND conversation=?3 AND session_scope='channel'",
        params![company.as_str(), connector, channel],
    )?
    .pop()
    .ok_or_else(|| ConversationError::Refused("channel binding disappeared".into()))
}

pub(super) fn lock(
    home: &Home,
    c: &Conversation,
) -> Result<instrukt_core::fsx::LockGuard, ConversationError> {
    use sha2::{Digest, Sha256};
    let digest = hex::encode(&Sha256::digest(c.semantic_key.as_bytes())[..8]);
    Ok(instrukt_core::fsx::LockGuard::acquire(
        &home.state_dir().join(format!("conversation-{digest}.lock")),
        std::time::Duration::from_secs(120),
    )?)
}

pub(super) fn set_binding_failure(
    state: &RunnerState,
    c: &Conversation,
    failure: Option<&str>,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE connected_conversations SET failure=?4 WHERE company=?1 AND connector=?2 AND conversation=?3",
        params![c.company.as_str(), c.connector, c.conversation, failure],
    )
    .map(|_| ())
}

pub(super) fn set_binding_session(
    state: &RunnerState,
    c: &Conversation,
    session: &SessionRef,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE connected_conversations SET session=?4 WHERE company=?1 AND connector=?2 AND conversation=?3",
        params![c.company.as_str(), c.connector, c.conversation, session.to_string()],
    )
    .map(|_| ())
}

pub(super) fn set_binding_display_title(
    state: &RunnerState,
    c: &Conversation,
    title: &str,
    has_display: bool,
    default_title: &str,
) -> Result<(), StateError> {
    match c.session_scope {
        BindingScope::Conversation | BindingScope::Channel => exec(
            state,
            "UPDATE connected_conversations SET display_title=?4 WHERE company=?1 AND connector=?2 AND conversation=?3 AND (display_title IS NULL OR display_title=?6) AND (?5 OR display_title IS NULL)",
            params![c.company.as_str(), c.connector, c.conversation, title, has_display, default_title],
        ),
        BindingScope::Company => exec(
            state,
            "UPDATE connected_conversations SET display_title=?4 WHERE company=?1 AND connector=?2 AND conversation=?3 AND session_scope='company' AND display_title IS NULL",
            params![c.company.as_str(), c.connector, c.conversation, default_binding_title(c.session_scope, &c.connector)],
        ),
    }
    .map(|_| ())
}

pub(super) fn set_binding_request(
    state: &RunnerState,
    c: &Conversation,
    opening_conversation: &str,
    opening_message: &str,
    request_json: &str,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE connected_conversations SET opening=?4, opening_conversation=?6, request=?5 WHERE company=?1 AND connector=?2 AND conversation=?3",
        params![c.company.as_str(), c.connector, c.conversation, opening_message, request_json, opening_conversation],
    )
    .map(|_| ())
}

pub(super) fn load_turn(
    state: &RunnerState,
    k: &TurnKey<'_>,
) -> Result<Option<TurnRecord>, ConversationError> {
    let raw = state
        .read(|conn, path| {
            conn.query_row(
                "SELECT sender_name,sender_email,sender_is_admin,attempt_status,dispatch_command_id,observed_run_id,boundary,voice_echo_attempted_at,replied_at,updated_at,edited_at,edit_feedback_at,channel FROM conversation_turns WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4",
                params![k.company.as_str(), k.connector, k.conversation, k.message],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, i32>(2)? != 0,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, Option<String>>(10)?,
                        r.get::<_, Option<String>>(11)?,
                        r.get::<_, Option<String>>(12)?,
                    ))
                },
            )
            .optional()
            .map_err(state::sql(path))
        })?
        .flatten();
    let Some((
        sender_name,
        sender_email,
        sender_is_admin,
        attempt_status,
        dispatch_command_id,
        observed_run_id,
        boundary,
        voice_echo_attempted_at,
        replied_at,
        updated_at,
        edited_at,
        edit_feedback_at,
        channel,
    )) = raw
    else {
        return Ok(None);
    };
    let attempt_status = AttemptStatus::parse(&attempt_status).ok_or_else(|| {
        ConversationError::Refused(format!("unknown attempt_status `{attempt_status}`"))
    })?;
    let time = |column: &str, text: Option<String>| -> Result<Option<Timestamp>, _> {
        text.map(|text| {
            text.parse()
                .map_err(|e| ConversationError::Refused(format!("invalid {column}: {e}")))
        })
        .transpose()
    };
    let voice_echo_attempted_at = time("voice_echo_attempted_at", voice_echo_attempted_at)?;
    let replied_at = time("replied_at", replied_at)?;
    let edited_at = time("edited_at", edited_at)?;
    let edit_feedback_at = time("edit_feedback_at", edit_feedback_at)?;
    let updated_at = updated_at
        .parse()
        .map_err(|e| ConversationError::Refused(format!("invalid updated_at: {e}")))?;
    Ok(Some(TurnRecord {
        sender_name,
        sender_email,
        sender_is_admin,
        attempt_status,
        dispatch_command_id,
        observed_run_id,
        boundary,
        voice_echo_attempted_at,
        replied_at,
        edited_at,
        edit_feedback_at,
        channel,
        updated_at,
    }))
}

pub(super) fn record_waiting_failure(
    state: &RunnerState,
    k: &TurnKey<'_>,
    sender: &str,
    is_direct: bool,
    failure: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "INSERT INTO conversation_turns(company,connector,conversation,message,sender,is_direct,attempt_status,retry_count,failure,updated_at) VALUES (?1,?2,?3,?4,?5,?6,'retry_pending',0,?7,?8) ON CONFLICT(company,connector,conversation,message) DO UPDATE SET failure=excluded.failure,updated_at=excluded.updated_at WHERE conversation_turns.settled_at IS NULL",
        params![k.company.as_str(), k.connector, k.conversation, k.message, sender, i32::from(is_direct), failure, stamp(now)],
    )
    .map(|_| ())
}

/// Record that the turn of this message carries the edit made at `edited_at`,
/// before its sender is admitted. Every later write to the row keeps it.
pub(super) fn claim_edit(
    state: &RunnerState,
    k: &TurnKey<'_>,
    sender: &str,
    is_direct: bool,
    edited_at: Timestamp,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "INSERT INTO conversation_turns(company,connector,conversation,message,sender,is_direct,attempt_status,retry_count,edited_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,'retry_pending',0,?7,?8) ON CONFLICT DO NOTHING",
        params![k.company.as_str(), k.connector, k.conversation, k.message, sender, i32::from(is_direct), stamp(edited_at), stamp(now)],
    )
    .map(|_| ())
}

/// Record the one fixed reply to an edit of a message the agent received,
/// leaving its turn as it is.
pub(super) fn record_edit_feedback(
    state: &RunnerState,
    k: &TurnKey<'_>,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE conversation_turns SET edit_feedback_at=?5 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4",
        params![k.company.as_str(), k.connector, k.conversation, k.message, stamp(now)],
    )
    .map(|_| ())
}

/// Settle an edited message that was not taken up, with the one fixed reply to
/// it.
pub(super) fn settle_declined_edit(
    state: &RunnerState,
    k: &TurnKey<'_>,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE conversation_turns SET attempt_status='settled',settled_at=?5,edit_feedback_at=?5,failure=NULL,updated_at=?5 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4 AND settled_at IS NULL",
        params![k.company.as_str(), k.connector, k.conversation, k.message, stamp(now)],
    )
    .map(|_| ())
}

/// Whether a turn of the message written at `written_at` can have been pruned.
/// Pruning takes the oldest `settled_at` first and a turn settles after its
/// message is written, so a turn that is kept and settled before `written_at`
/// excludes it.
pub(super) fn turn_may_be_pruned(
    state: &RunnerState,
    k: &TurnKey<'_>,
    channel: Option<&str>,
    written_at: Timestamp,
) -> Result<bool, StateError> {
    let company_owned = super::_binding::company_owned_turns_sql("t", "c.conversation");
    let company_match = super::_binding::company_binding_matches_turn_sql("c.conversation", "?3");
    let query = format!(
        "SELECT EXISTS(
            SELECT 1 FROM connected_conversations c
            WHERE c.company=?1 AND c.connector=?2 AND c.turns_pruned=1
              AND (c.conversation=?3 OR (c.session_scope='company' AND {company_match})
                   OR (c.session_scope='channel' AND c.conversation=?5))
              AND NOT EXISTS(
                SELECT 1 FROM conversation_turns t
                WHERE t.company=c.company AND t.connector=c.connector AND t.settled_at < ?4
                  AND ((t.conversation=c.conversation AND t.channel IS NULL)
                       OR t.channel=c.conversation
                       OR (c.session_scope='company' AND {company_owned}))))"
    );
    Ok(state
        .read(|conn, path| {
            conn.query_row(
                &query,
                params![
                    k.company.as_str(),
                    k.connector,
                    k.conversation,
                    stamp(written_at),
                    channel
                ],
                |r| r.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false))
}

pub(super) fn delete_undispatched_turn(
    state: &RunnerState,
    k: &TurnKey<'_>,
) -> Result<(), StateError> {
    exec(
        state,
        "DELETE FROM conversation_turns WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4 AND dispatch_command_id IS NULL AND voice_echo_attempted_at IS NULL AND settled_at IS NULL",
        params![k.company.as_str(), k.connector, k.conversation, k.message],
    )
    .map(|_| ())
}

/// Post-effect marker recording that a platform voice transcript echo was
/// attempted for this message so redeliveries, retry loops, and restarts do
/// not repost the transcript. Preserves existing attempt status and fields.
pub(super) fn record_voice_echo_attempted(
    state: &RunnerState,
    k: &TurnKey<'_>,
    sender: &str,
    is_direct: bool,
    now: Timestamp,
) -> Result<(), StateError> {
    let at = stamp(now);
    exec(
        state,
        "INSERT INTO conversation_turns(company,connector,conversation,message,sender,is_direct,attempt_status,retry_count,voice_echo_attempted_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,'retry_pending',0,?7,?7) ON CONFLICT(company,connector,conversation,message) DO UPDATE SET voice_echo_attempted_at=coalesce(conversation_turns.voice_echo_attempted_at,excluded.voice_echo_attempted_at),updated_at=excluded.updated_at",
        params![k.company.as_str(), k.connector, k.conversation, k.message, sender, i32::from(is_direct), at],
    )
    .map(|_| ())
}

pub(super) fn record_dispatched(
    state: &RunnerState,
    turn: &DispatchedTurn<'_>,
) -> Result<(), StateError> {
    state.write(|tx| {
        tx.execute(
            "INSERT INTO conversation_turns(company,connector,conversation,message,sender,sender_name,sender_email,sender_is_admin,is_direct,attempt_status,retry_count,dispatch_command_id,observed_run_id,boundary,packet_ref,reply_reference,channel,failure,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,'dispatched',0,?10,NULL,?11,?12,?13,?14,NULL,?15) ON CONFLICT(company,connector,conversation,message) DO UPDATE SET sender=excluded.sender,sender_name=excluded.sender_name,sender_email=excluded.sender_email,sender_is_admin=excluded.sender_is_admin,is_direct=excluded.is_direct,attempt_status='dispatched',dispatch_command_id=coalesce(excluded.dispatch_command_id,conversation_turns.dispatch_command_id),observed_run_id=NULL,boundary=excluded.boundary,packet_ref=excluded.packet_ref,reply_reference=coalesce(excluded.reply_reference,conversation_turns.reply_reference),channel=excluded.channel,failure=NULL,updated_at=excluded.updated_at WHERE conversation_turns.settled_at IS NULL",
            params![turn.key.company.as_str(), turn.key.connector, turn.key.conversation, turn.key.message, turn.sender, turn.sender_name, turn.sender_email, i32::from(turn.sender_is_admin), i32::from(turn.is_direct), turn.dispatch_command_id, turn.boundary, turn.packet_ref, turn.reply_reference, turn.channel, stamp(turn.now)],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        match turn.channel.zip(turn.gives) {
            Some((channel, given)) => offer_within(tx, &turn.key, Offer { channel, given }),
            None => Ok(()),
        }
    })
}

/// Record what a message sent again gives the agent of its channel.
pub(super) fn record_offer(
    state: &RunnerState,
    k: &TurnKey<'_>,
    offer: Offer<'_>,
) -> Result<(), StateError> {
    state.write(|tx| offer_within(tx, k, offer))
}

pub(super) fn set_dispatch_command_id(
    state: &RunnerState,
    k: &TurnKey<'_>,
    command_id: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE conversation_turns SET dispatch_command_id=?5,failure=NULL,updated_at=?6 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4 AND settled_at IS NULL",
        params![k.company.as_str(), k.connector, k.conversation, k.message, command_id, stamp(now)],
    )
    .map(|_| ())
}

pub(super) fn clear_rejected_dispatch(
    state: &RunnerState,
    k: &TurnKey<'_>,
    failure: Option<&str>,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE conversation_turns SET attempt_status='retry_pending',dispatch_command_id=NULL,observed_run_id=NULL,failure=?5,updated_at=?6 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4 AND settled_at IS NULL",
        params![k.company.as_str(), k.connector, k.conversation, k.message, failure, stamp(now)],
    )
    .map(|_| ())
}

pub(super) fn record_observed_run(
    state: &RunnerState,
    k: &TurnKey<'_>,
    run_id: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE conversation_turns SET observed_run_id=?5,failure=NULL,updated_at=?6 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4 AND attempt_status='dispatched' AND settled_at IS NULL",
        params![k.company.as_str(), k.connector, k.conversation, k.message, run_id, stamp(now)],
    )
    .map(|_| ())
}

pub(super) fn mark_retry_pending(
    state: &RunnerState,
    k: &TurnKey<'_>,
    failure: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE conversation_turns SET attempt_status='retry_pending',retry_count=retry_count+1,failure=?5,updated_at=?6 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4 AND settled_at IS NULL",
        params![k.company.as_str(), k.connector, k.conversation, k.message, failure, stamp(now)],
    )
    .map(|_| ())
}

pub(super) fn set_turn_failure(
    state: &RunnerState,
    k: &TurnKey<'_>,
    failure: Option<&str>,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "UPDATE conversation_turns SET failure=?5,updated_at=?6 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4 AND settled_at IS NULL",
        params![k.company.as_str(), k.connector, k.conversation, k.message, failure, stamp(now)],
    )
    .map(|_| ())
}

/// Settle the message `k` with `sql`, and with it what the message gave the
/// agent of its channel. False when it was settled already.
fn settled(
    state: &RunnerState,
    k: &TurnKey<'_>,
    sql: &str,
    values: impl Params,
) -> Result<bool, StateError> {
    state.write(|tx: &Transaction<'_>| {
        let changed = tx
            .execute(sql, values)
            .map_err(state::sql(&state::db_path(tx)))?;
        if changed > 0 {
            settle_within(tx, k)?;
        }
        Ok(changed > 0)
    })
}

pub(super) fn mark_settled(
    state: &RunnerState,
    k: &TurnKey<'_>,
    failure: Option<&str>,
    now: Timestamp,
) -> Result<bool, StateError> {
    settled(
        state,
        k,
        "UPDATE conversation_turns SET attempt_status='settled',settled_at=coalesce(settled_at,?5),failure=?6,updated_at=?5 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4 AND settled_at IS NULL",
        params![
            k.company.as_str(),
            k.connector,
            k.conversation,
            k.message,
            stamp(now),
            failure
        ],
    )
}

pub(super) fn upsert_settled_terminal_error(
    state: &RunnerState,
    k: &TurnKey<'_>,
    sender: &str,
    is_direct: bool,
    failure: &str,
    now: Timestamp,
) -> Result<bool, StateError> {
    settled(
        state,
        k,
        "INSERT INTO conversation_turns(company,connector,conversation,message,sender,is_direct,attempt_status,retry_count,failure,settled_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,'settled',0,?7,?8,?8) ON CONFLICT(company,connector,conversation,message) DO UPDATE SET attempt_status='settled',failure=excluded.failure,settled_at=coalesce(conversation_turns.settled_at,excluded.settled_at),updated_at=excluded.updated_at WHERE conversation_turns.settled_at IS NULL",
        params![
            k.company.as_str(),
            k.connector,
            k.conversation,
            k.message,
            sender,
            i32::from(is_direct),
            failure,
            stamp(now)
        ],
    )
}

/// Post-effect settlement executed by `instrukt company reply`, preserving
/// `dispatch_command_id`, `observed_run_id`, `boundary`, `packet_ref`, and
/// speaker columns until the active turn exits. An agent that answers has what
/// the message gave it.
pub(super) fn mark_replied(
    state: &RunnerState,
    k: &TurnKey<'_>,
    provider_post_id: Option<&str>,
    replied_at: Timestamp,
    now: Timestamp,
) -> Result<(), StateError> {
    state.write(|tx| {
        tx.execute(
            "UPDATE conversation_turns SET replied_at=coalesce(replied_at,?5),provider_post_id=coalesce(provider_post_id,?6),failure=NULL,updated_at=?7 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4",
        params![k.company.as_str(), k.connector, k.conversation, k.message, stamp(replied_at), provider_post_id, stamp(now)],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        settle_within(tx, k)
    })
}

pub(super) fn turn_exists(state: &RunnerState, k: &TurnKey<'_>) -> Result<bool, StateError> {
    Ok(state
        .read(|conn, path| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4)",
                params![k.company.as_str(), k.connector, k.conversation, k.message],
                |r| r.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false))
}

pub(super) fn read_watermark(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
) -> Result<Option<WatermarkRecord>, StateError> {
    Ok(state
        .read(|conn, path| {
            conn.query_row(
                "SELECT watermark_us FROM connector_watermarks WHERE company=?1 AND connector=?2",
                params![company.as_str(), connector],
                |r| {
                    Ok(WatermarkRecord {
                        watermark_us: r.get(0)?,
                    })
                },
            )
            .optional()
            .map_err(state::sql(path))
        })?
        .flatten())
}

pub(super) fn advance_watermark(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    watermark_us: i64,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "INSERT INTO connector_watermarks(company,connector,watermark_us,failure,updated_at) VALUES (?1,?2,?3,NULL,?4) ON CONFLICT(company,connector) DO UPDATE SET watermark_us=excluded.watermark_us,failure=NULL,updated_at=excluded.updated_at",
        params![company.as_str(), connector, watermark_us, stamp(now)],
    )
    .map(|_| ())
}

pub(super) fn record_watermark_failure(
    state: &RunnerState,
    company: &ProjectSlug,
    connector: &str,
    failure: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    exec(
        state,
        "INSERT INTO connector_watermarks(company,connector,watermark_us,failure,updated_at) VALUES (?1,?2,NULL,?3,?4) ON CONFLICT(company,connector) DO UPDATE SET failure=excluded.failure,updated_at=excluded.updated_at",
        params![company.as_str(), connector, failure, stamp(now)],
    )
    .map(|_| ())
}

/// Prune settled `conversation_turns` older than 30 days after `settled_at` or
/// exceeding 1,000 settled rows per binding in bounded batches of at most 100
/// rows oldest `settled_at` first, atomically setting `turns_pruned = 1`.
pub fn prune_settled_turns(home: &Home, now: Timestamp) -> Result<usize, ConversationError> {
    let state = RunnerState::new(home);
    let cutoff = stamp(now - SETTLED_TURN_RETENTION);
    let company_match =
        super::_binding::company_binding_matches_turn_sql("c.conversation", "t.conversation");
    let query = format!(
        "WITH resolved AS (
            SELECT t.rowid AS rid, t.company, t.connector, t.settled_at,
                   coalesce(t.channel, (SELECT c.conversation FROM connected_conversations c
                    WHERE c.company=t.company AND c.connector=t.connector
                      AND (c.conversation=t.conversation
                           OR (c.session_scope='company' AND {company_match}))
                    ORDER BY c.session_scope='conversation' DESC LIMIT 1), t.conversation) AS bconv
            FROM conversation_turns t WHERE t.settled_at IS NOT NULL
        ), ranked AS (
            SELECT rid, company, connector, bconv, settled_at,
                   ROW_NUMBER() OVER (PARTITION BY company, connector, bconv ORDER BY settled_at DESC, rid DESC) AS brank
            FROM resolved
        )
        SELECT rid, company, connector, bconv FROM ranked
        WHERE settled_at < ?1 OR brank > ?2 ORDER BY settled_at ASC, rid ASC LIMIT ?3"
    );
    let candidates: Vec<(i64, String, String, String)> = state
        .read(|conn, path| {
            let mut stmt = conn.prepare(&query).map_err(state::sql(path))?;
            stmt.query_map(
                params![cutoff, MAX_SETTLED_TURNS_PER_BINDING, PRUNE_BATCH_LIMIT],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(state::sql(path))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(state::sql(path))
        })?
        .unwrap_or_default();
    if candidates.is_empty() {
        return Ok(0);
    }
    let deleted = state.write::<_, StateError>(|tx| {
        let path = state::db_path(tx);
        let mut deleted = 0usize;
        let mut affected = std::collections::BTreeSet::new();
        for (rid, company, connector, bconv) in &candidates {
            let changed = tx
                .execute("DELETE FROM conversation_turns WHERE rowid=?1 AND settled_at IS NOT NULL", [rid])
                .map_err(state::sql(&path))?;
            if changed > 0 {
                deleted += changed;
                affected.insert((company.as_str(), connector.as_str(), bconv.as_str()));
            }
        }
        for (company, connector, bconv) in affected {
            tx.execute(
                "UPDATE connected_conversations SET turns_pruned=1 WHERE company=?1 AND connector=?2 AND conversation=?3",
                params![company, connector, bconv],
            )
            .map_err(state::sql(&path))?;
        }
        Ok(deleted)
    })?;
    if deleted > 0 {
        tracing::info!(target: LOG_TARGET, event = "conversation_turns_pruned", deleted);
    }
    Ok(deleted)
}

/// Retire settled `conversation_turns` and `connector_watermarks` rows for
/// connectors/companies no longer declared, and what is kept of a channel that
/// no longer has one agent.
pub fn prune_removed_connectors(home: &Home) -> Result<(), ConversationError> {
    let mut configured = Vec::new();
    // A company that cannot be read keeps what it has.
    let mut channels: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    for (company, config) in company_homes(home)? {
        match config.and_then(|config| config.connectors()) {
            Ok(connectors) => {
                for declared in connectors {
                    let served = declared_values(&declared.entry);
                    channels.extend(served.set(CHANNEL_AGENTS).into_iter().flatten().map(
                        |channel| {
                            (
                                company.to_string(),
                                Some(declared.key.clone()),
                                Some(channel.clone()),
                            )
                        },
                    ));
                    configured.push((company.to_string(), Some(declared.key)));
                }
            }
            Err(ConfigError::NoLayer { .. }) => {}
            Err(_) => {
                configured.push((company.to_string(), None));
                channels.push((company.to_string(), None, None));
            }
        }
    }
    let configured_json = serde_json::to_string(&configured)?;
    let state = RunnerState::new(home);
    let absent = "NOT EXISTS(SELECT 1 FROM json_each(?1) WHERE value->>0=company AND (value->>1 IS NULL OR value->>1=connector))";
    let needs_work = state
        .read(|conn, path| {
            conn.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM connector_watermarks WHERE {absent}) OR EXISTS(SELECT 1 FROM conversation_turns WHERE settled_at IS NOT NULL AND {absent})"),
                [&configured_json],
                |row| row.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false);
    if needs_work {
        state.write::<_, StateError>(|tx| {
            let path = state::db_path(tx);
            for sql in [
                format!("DELETE FROM connector_watermarks WHERE {absent}"),
                format!("DELETE FROM conversation_turns WHERE settled_at IS NOT NULL AND {absent}"),
            ] {
                tx.execute(&sql, [&configured_json])
                    .map_err(state::sql(&path))?;
            }
            Ok(())
        })?;
    }
    super::_channel_store::prune_channels(&state, &serde_json::to_string(&channels)?)?;
    crate::website_chat::_store::prune_removed_connector_conversations(home, &configured_json)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::state_db::StateDb;

    #[test]
    fn owns_session_matches_recorded_connected_conversations_only()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        drop(StateDb::open(&home)?);
        let state = RunnerState::new(&home);
        let owned = SessionRef::parse("t3:company-conv")?;
        let other = SessionRef::parse("t3:adhoc-session")?;

        assert!(!owns_session(&state, &owned)?);
        state.write(|tx| -> Result<(), StateError> {
            tx.execute(
                "INSERT INTO connected_conversations (company, connector, conversation, semantic_key, session)
                 VALUES ('acme', 'slack', 'c1', 'k:conv', ?1)",
                [owned.to_string()],
            )
            .map_err(state::sql(&state::db_path(tx)))?;
            Ok(())
        })?;

        assert!(owns_session(&state, &owned)?);
        assert!(!owns_session(&state, &other)?);
        Ok(())
    }
}
