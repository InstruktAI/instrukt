//! Minimal durable storage for website chat sessions and transcript messages in
//! `state/helpdesk.db` (schema v2: `website_chat_conversations` and
//! `website_chat_messages`, per `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`),
//! serialized under `state/helpdesk.lock` with `PRAGMA secure_delete = ON` and
//! `VACUUM`/WAL reclamation on deletions. Local domain events
//! (`company.website_chat.reply_posted` and `company.website_chat.visitor_verified`)
//! are appended to `events` in `state/instrukt.db` after committing the
//! transcript row (never nesting locks and without a local outbox).

use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use instrukt_runner::event_log::record_local_on;
use instrukt_runner::events::{
    EmissionContext, EventHomeOwner, WebsiteChatReplyPosted, WebsiteChatVisitorVerified,
};
use instrukt_runner::jailed::HelpdeskStore;
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::{SignedDuration, Timestamp};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};

/// Maximum messages returned on initial stream restore (`Last-Event-ID: 0`)
/// or reconnect catch-up.
pub const HISTORY_REPLAY_LIMIT: usize = 200;

/// Retention horizon for idle website chat conversations pruned during
/// `maintain_conversations`.
pub const IDLE_CONVERSATION_RETENTION: SignedDuration = SignedDuration::from_hours(30 * 24);

/// Minimum elapsed time before bumping `last_seen_at` on read traffic.
pub const LAST_SEEN_TOUCH_INTERVAL: SignedDuration = SignedDuration::from_hours(1);

/// Author role of a persisted website chat transcript message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatAuthor {
    Visitor,
    Agent,
    Notice,
}

impl ChatAuthor {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Visitor => "visitor",
            Self::Agent => "agent",
            Self::Notice => "notice",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "visitor" => Some(Self::Visitor),
            "agent" => Some(Self::Agent),
            "notice" => Some(Self::Notice),
            _ => None,
        }
    }
}

/// One persisted website chat conversation (never holds the raw bearer token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredConversation {
    pub id: String,
    pub company: String,
    pub connector: String,
    pub origin: String,
    pub created_at: Timestamp,
    pub last_seen_at: Timestamp,
}

/// One persisted transcript row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMessage {
    pub seq: i64,
    pub conversation: String,
    pub author: ChatAuthor,
    pub client_id: Option<String>,
    pub body: String,
    pub created_at: Timestamp,
}

/// Newly created session returning the raw 256-bit bearer token once to the
/// originating browser.
pub struct CreatedSession {
    pub conversation: StoredConversation,
    pub bearer_token: String,
}

impl std::fmt::Debug for CreatedSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedSession")
            .field("conversation", &self.conversation)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WebsiteStoreError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error("website chat conversation `{0}` does not exist")]
    UnknownConversation(String),
    #[error("failed to generate cryptographic session material")]
    RandomFailed,
    #[error("failed to encode website chat event: {0}")]
    EventEncode(String),
}

fn random_hex<const N: usize>() -> Result<String, WebsiteStoreError> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; N];
    rng.fill(&mut bytes)
        .map_err(|_| WebsiteStoreError::RandomFailed)?;
    Ok(hex::encode(bytes))
}

/// Computes the 32-byte SHA-256 digest stored in `token_hash`.
pub fn hash_bearer_token(token: &str) -> [u8; 32] {
    let digest = Sha256::digest(token.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn emission_context(home: &Home, now: Timestamp) -> EmissionContext {
    let source = instrukt_core::machine::existing_machine_id(home)
        .ok()
        .flatten()
        .map(|id| id.as_str().to_owned())
        .unwrap_or_else(|| "local".to_owned());
    EmissionContext {
        source,
        time: now,
        project_owner: EventHomeOwner::Unresolved,
        caller_session: None,
    }
}

fn parse_timestamp(path: &std::path::Path, raw: &str) -> Result<Timestamp, StateError> {
    raw.parse::<Timestamp>().map_err(|err| {
        state::invalid(
            path,
            format!("invalid website chat timestamp `{raw}`: {err}"),
        )
    })
}

fn parse_author(path: &std::path::Path, raw: &str) -> Result<ChatAuthor, StateError> {
    ChatAuthor::parse(raw)
        .ok_or_else(|| state::invalid(path, format!("invalid website chat author `{raw}`")))
}

/// Lazily creates a new browser session and persists its first visitor message
/// in one SQLite transaction.
pub fn create_session_with_message(
    home: &Home,
    company: &str,
    connector: &str,
    origin: &str,
    client_id: &str,
    body: &str,
    now: Timestamp,
) -> Result<(CreatedSession, StoredMessage), WebsiteStoreError> {
    let conversation_id = random_hex::<16>()?;
    let bearer_token = random_hex::<32>()?;
    let token_hash = hash_bearer_token(&bearer_token);
    let now_str = now.to_string();
    let helpdesk = HelpdeskStore::new(home);
    let (conversation, message) = helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO website_chat_conversations
                 (id, company, connector, token_hash, origin, created_at, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![
                conversation_id,
                company,
                connector,
                token_hash.as_slice(),
                origin,
                now_str
            ],
        )
        .map_err(state::sql(&path))?;
        tx.execute(
            "INSERT INTO website_chat_messages
                 (conversation, author, client_id, body, created_at)
             VALUES (?1, 'visitor', ?2, ?3, ?4)",
            params![conversation_id, client_id, body, now_str],
        )
        .map_err(state::sql(&path))?;
        let seq = tx.last_insert_rowid();
        Ok((
            StoredConversation {
                id: conversation_id.clone(),
                company: company.to_owned(),
                connector: connector.to_owned(),
                origin: origin.to_owned(),
                created_at: now,
                last_seen_at: now,
            },
            StoredMessage {
                seq,
                conversation: conversation_id.clone(),
                author: ChatAuthor::Visitor,
                client_id: Some(client_id.to_owned()),
                body: body.to_owned(),
                created_at: now,
            },
        ))
    })?;
    Ok((
        CreatedSession {
            conversation,
            bearer_token,
        },
        message,
    ))
}

/// Lock-free WAL lookup of a visitor conversation by opaque bearer token,
/// scoped to `(company, connector)`.
pub fn authenticate_token(
    home: &Home,
    company: &str,
    connector: &str,
    raw_token: &str,
) -> Result<Option<StoredConversation>, WebsiteStoreError> {
    if raw_token.len() != 64 || !raw_token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let token_hash = hash_bearer_token(raw_token);
    let helpdesk = HelpdeskStore::new(home);
    let found = helpdesk.read(|conn, path| {
        let row: Option<(String, String, String, String, String, String)> = conn
            .query_row(
                "SELECT id, company, connector, origin, created_at, last_seen_at
                 FROM website_chat_conversations
                 WHERE token_hash = ?1 AND company = ?2 AND connector = ?3",
                params![token_hash.as_slice(), company, connector],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(state::sql(path))?;
        match row {
            None => Ok(None),
            Some((id, company, connector, origin, created_at, last_seen_at)) => {
                Ok(Some(StoredConversation {
                    id,
                    company,
                    connector,
                    origin,
                    created_at: parse_timestamp(path, &created_at)?,
                    last_seen_at: parse_timestamp(path, &last_seen_at)?,
                }))
            }
        }
    })?;
    Ok(found.flatten())
}

/// Updates `last_seen_at` at most once per [`LAST_SEEN_TOUCH_INTERVAL`].
pub fn touch_last_seen_if_stale(
    home: &Home,
    conversation_id: &str,
    previous: Timestamp,
    now: Timestamp,
) -> Result<(), WebsiteStoreError> {
    if now.duration_since(previous) < LAST_SEEN_TOUCH_INTERVAL {
        return Ok(());
    }
    let helpdesk = HelpdeskStore::new(home);
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE website_chat_conversations SET last_seen_at = ?1 WHERE id = ?2",
            params![now.to_string(), conversation_id],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })?;
    Ok(())
}

/// Persists a visitor message idempotently by `(conversation, client_id)`.
/// Returns `(message, inserted)` where `inserted == false` on duplicate retry.
pub fn append_visitor_message(
    home: &Home,
    conversation_id: &str,
    client_id: &str,
    body: &str,
    now: Timestamp,
) -> Result<(StoredMessage, bool), WebsiteStoreError> {
    let now_str = now.to_string();
    let helpdesk = HelpdeskStore::new(home);
    let result = helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let changed = tx
            .execute(
                "INSERT OR IGNORE INTO website_chat_messages
                     (conversation, author, client_id, body, created_at)
                 VALUES (?1, 'visitor', ?2, ?3, ?4)",
                params![conversation_id, client_id, body, now_str],
            )
            .map_err(state::sql(&path))?;
        let inserted = changed > 0;
        let (seq, author_str, stored_body, created_str): (i64, String, String, String) = tx
            .query_row(
                "SELECT seq, author, body, created_at
                 FROM website_chat_messages
                 WHERE conversation = ?1 AND client_id = ?2",
                params![conversation_id, client_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(state::sql(&path))?;
        if inserted {
            tx.execute(
                "UPDATE website_chat_conversations SET last_seen_at = ?1 WHERE id = ?2",
                params![now_str, conversation_id],
            )
            .map_err(state::sql(&path))?;
        }
        Ok((
            StoredMessage {
                seq,
                conversation: conversation_id.to_owned(),
                author: parse_author(&path, &author_str)?,
                client_id: Some(client_id.to_owned()),
                body: stored_body,
                created_at: parse_timestamp(&path, &created_str)?,
            },
            inserted,
        ))
    })?;
    Ok(result)
}

/// Persists an agent reply or system notice in `state/helpdesk.db`
/// (`website_chat_messages`) under `state/helpdesk.lock` and then appends
/// `company.website_chat.reply_posted` (coordinates only, no reply text) to
/// `events` in `state/instrukt.db` (no nested locks, no local outbox).
pub fn append_reply_and_event(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    conversation_id: &str,
    author: ChatAuthor,
    body: &str,
    now: Timestamp,
) -> Result<StoredMessage, WebsiteStoreError> {
    let ctx = emission_context(home, now);
    let now_str = now.to_string();
    let helpdesk = HelpdeskStore::new(home);
    let written = helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM website_chat_conversations
                 WHERE id = ?1 AND company = ?2 AND connector = ?3",
                params![conversation_id, company.as_str(), connector],
                |row| row.get(0),
            )
            .optional()
            .map_err(state::sql(&path))?;
        if exists.is_none() {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO website_chat_messages
                 (conversation, author, client_id, body, created_at)
             VALUES (?1, ?2, NULL, ?3, ?4)",
            params![conversation_id, author.as_str(), body, now_str],
        )
        .map_err(state::sql(&path))?;
        let seq = tx.last_insert_rowid();
        tx.execute(
            "UPDATE website_chat_conversations SET last_seen_at = ?1 WHERE id = ?2",
            params![now_str, conversation_id],
        )
        .map_err(state::sql(&path))?;
        Ok(Some(StoredMessage {
            seq,
            conversation: conversation_id.to_owned(),
            author,
            client_id: None,
            body: body.to_owned(),
            created_at: now,
        }))
    })?;
    let Some(message) = written else {
        return Err(WebsiteStoreError::UnknownConversation(
            conversation_id.to_owned(),
        ));
    };
    let fact = WebsiteChatReplyPosted {
        company: company.clone(),
        connector: connector.to_owned(),
        conversation: conversation_id.to_owned(),
        seq: message.seq,
    };
    let envelope = fact
        .envelope(&ctx)
        .map_err(|err| WebsiteStoreError::EventEncode(err.to_string()))?;
    let state = RunnerState::new(home);
    state.write::<_, StateError>(|tx| record_local_on(tx, &envelope, now))?;
    Ok(message)
}

/// Persists a verification-complete transcript notice in `state/helpdesk.db`
/// under `state/helpdesk.lock` and then appends
/// `company.website_chat.visitor_verified` to `events` in `state/instrukt.db`
/// so `help-desk-flow` resumes answering in that conversation.
pub fn append_verified_notice_and_event(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    conversation_id: &str,
    notice_text: &str,
    now: Timestamp,
) -> Result<StoredMessage, WebsiteStoreError> {
    let ctx = emission_context(home, now);
    let now_str = now.to_string();
    let helpdesk = HelpdeskStore::new(home);
    let written = helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM website_chat_conversations
                 WHERE id = ?1 AND company = ?2 AND connector = ?3",
                params![conversation_id, company.as_str(), connector],
                |row| row.get(0),
            )
            .optional()
            .map_err(state::sql(&path))?;
        if exists.is_none() {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO website_chat_messages
                 (conversation, author, client_id, body, created_at)
             VALUES (?1, 'notice', NULL, ?2, ?3)",
            params![conversation_id, notice_text, now_str],
        )
        .map_err(state::sql(&path))?;
        let seq = tx.last_insert_rowid();
        tx.execute(
            "UPDATE website_chat_conversations SET last_seen_at = ?1 WHERE id = ?2",
            params![now_str, conversation_id],
        )
        .map_err(state::sql(&path))?;
        Ok(Some(StoredMessage {
            seq,
            conversation: conversation_id.to_owned(),
            author: ChatAuthor::Notice,
            client_id: None,
            body: notice_text.to_owned(),
            created_at: now,
        }))
    })?;
    let Some(message) = written else {
        return Err(WebsiteStoreError::UnknownConversation(
            conversation_id.to_owned(),
        ));
    };
    let fact = WebsiteChatVisitorVerified {
        company: company.clone(),
        connector: connector.to_owned(),
        conversation: conversation_id.to_owned(),
        seq: message.seq,
    };
    let envelope = fact
        .envelope(&ctx)
        .map_err(|err| WebsiteStoreError::EventEncode(err.to_string()))?;
    let state = RunnerState::new(home);
    state.write::<_, StateError>(|tx| record_local_on(tx, &envelope, now))?;
    Ok(message)
}

/// Idempotently persists a verification-complete transcript notice in
/// `state/helpdesk.db` (`website_chat_messages`) only when `(company, connector,
/// conversation_id)` matches an existing website chat conversation, emitting
/// `company.website_chat.visitor_verified` only on first insert.
///
/// Returns `Ok(None)` when no website chat conversation matches that exact
/// `(company, connector, conversation_id)` tuple, preserving company and
/// connector isolation.
pub fn append_verified_notice_if_conversation_exists(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    conversation_id: &str,
    client_id: &str,
    notice_text: &str,
    now: Timestamp,
) -> Result<Option<(StoredMessage, bool)>, WebsiteStoreError> {
    let ctx = emission_context(home, now);
    let now_str = now.to_string();
    let helpdesk = HelpdeskStore::new(home);
    let written = helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM website_chat_conversations
                 WHERE id = ?1 AND company = ?2 AND connector = ?3",
                params![conversation_id, company.as_str(), connector],
                |row| row.get(0),
            )
            .optional()
            .map_err(state::sql(&path))?;
        if exists.is_none() {
            return Ok(None);
        }
        let changed = tx
            .execute(
                "INSERT OR IGNORE INTO website_chat_messages
                     (conversation, author, client_id, body, created_at)
                 VALUES (?1, 'notice', ?2, ?3, ?4)",
                params![conversation_id, client_id, notice_text, now_str],
            )
            .map_err(state::sql(&path))?;
        let inserted = changed > 0;
        let (seq, author_str, stored_body, created_str): (i64, String, String, String) = tx
            .query_row(
                "SELECT seq, author, body, created_at
                 FROM website_chat_messages
                 WHERE conversation = ?1 AND client_id = ?2",
                params![conversation_id, client_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(state::sql(&path))?;
        if inserted {
            tx.execute(
                "UPDATE website_chat_conversations SET last_seen_at = ?1 WHERE id = ?2",
                params![now_str, conversation_id],
            )
            .map_err(state::sql(&path))?;
        }
        Ok(Some((
            StoredMessage {
                seq,
                conversation: conversation_id.to_owned(),
                author: parse_author(&path, &author_str)?,
                client_id: Some(client_id.to_owned()),
                body: stored_body,
                created_at: parse_timestamp(&path, &created_str)?,
            },
            inserted,
        )))
    })?;
    let Some((message, inserted)) = written else {
        return Ok(None);
    };
    if inserted {
        let fact = WebsiteChatVisitorVerified {
            company: company.clone(),
            connector: connector.to_owned(),
            conversation: conversation_id.to_owned(),
            seq: message.seq,
        };
        let envelope = fact
            .envelope(&ctx)
            .map_err(|err| WebsiteStoreError::EventEncode(err.to_string()))?;
        let state = RunnerState::new(home);
        state.write::<_, StateError>(|tx| record_local_on(tx, &envelope, now))?;
    }
    Ok(Some((message, inserted)))
}
/// `(company, connector)`.
pub fn read_message(
    home: &Home,
    company: &str,
    connector: &str,
    conversation_id: &str,
    seq: i64,
) -> Result<Option<(StoredConversation, StoredMessage)>, WebsiteStoreError> {
    struct RawMessageJoin {
        id: String,
        company: String,
        connector: String,
        origin: String,
        conv_created: String,
        last_seen: String,
        seq: i64,
        author: String,
        client_id: Option<String>,
        body: String,
        msg_created: String,
    }
    let helpdesk = HelpdeskStore::new(home);
    let found = helpdesk.read(|conn, path| {
        let row: Option<RawMessageJoin> = conn
            .query_row(
                "SELECT c.id, c.company, c.connector, c.origin, c.created_at, c.last_seen_at,
                        m.seq, m.author, m.client_id, m.body, m.created_at
                 FROM website_chat_messages m
                 JOIN website_chat_conversations c ON c.id = m.conversation
                 WHERE c.id = ?1 AND c.company = ?2 AND c.connector = ?3 AND m.seq = ?4",
                params![conversation_id, company, connector, seq],
                |row| {
                    Ok(RawMessageJoin {
                        id: row.get(0)?,
                        company: row.get(1)?,
                        connector: row.get(2)?,
                        origin: row.get(3)?,
                        conv_created: row.get(4)?,
                        last_seen: row.get(5)?,
                        seq: row.get(6)?,
                        author: row.get(7)?,
                        client_id: row.get(8)?,
                        body: row.get(9)?,
                        msg_created: row.get(10)?,
                    })
                },
            )
            .optional()
            .map_err(state::sql(path))?;
        match row {
            None => Ok(None),
            Some(r) => Ok(Some((
                StoredConversation {
                    id: r.id.clone(),
                    company: r.company,
                    connector: r.connector,
                    origin: r.origin,
                    created_at: parse_timestamp(path, &r.conv_created)?,
                    last_seen_at: parse_timestamp(path, &r.last_seen)?,
                },
                StoredMessage {
                    seq: r.seq,
                    conversation: r.id,
                    author: parse_author(path, &r.author)?,
                    client_id: r.client_id,
                    body: r.body,
                    created_at: parse_timestamp(path, &r.msg_created)?,
                },
            ))),
        }
    })?;
    Ok(found.flatten())
}

/// Lock-free WAL query for stream catch-up (`Last-Event-ID`). When `after_seq == 0`,
/// returns up to `limit` newest messages in ascending `seq` order so initial
/// restore bounds memory cleanly.
pub fn messages_after(
    home: &Home,
    conversation_id: &str,
    after_seq: i64,
    limit: usize,
) -> Result<Vec<StoredMessage>, WebsiteStoreError> {
    let capped = limit.clamp(1, HISTORY_REPLAY_LIMIT) as i64;
    let helpdesk = HelpdeskStore::new(home);
    let found = helpdesk.read(|conn, path| {
        if after_seq <= 0 {
            let mut stmt = conn
                .prepare(
                    "SELECT seq, author, client_id, body, created_at
                     FROM website_chat_messages
                     WHERE conversation = ?1
                     ORDER BY seq DESC
                     LIMIT ?2",
                )
                .map_err(state::sql(path))?;
            let rows = stmt
                .query_map(params![conversation_id, capped], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))?;
            let mut out = Vec::with_capacity(rows.len());
            for (seq, author, client_id, body, created_at) in rows.into_iter().rev() {
                out.push(StoredMessage {
                    seq,
                    conversation: conversation_id.to_owned(),
                    author: parse_author(path, &author)?,
                    client_id,
                    body,
                    created_at: parse_timestamp(path, &created_at)?,
                });
            }
            Ok(out)
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT seq, author, client_id, body, created_at
                     FROM website_chat_messages
                     WHERE conversation = ?1 AND seq > ?2
                     ORDER BY seq ASC
                     LIMIT ?3",
                )
                .map_err(state::sql(path))?;
            let rows = stmt
                .query_map(params![conversation_id, after_seq, capped], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))?;
            let mut out = Vec::with_capacity(rows.len());
            for (seq, author, client_id, body, created_at) in rows {
                out.push(StoredMessage {
                    seq,
                    conversation: conversation_id.to_owned(),
                    author: parse_author(path, &author)?,
                    client_id,
                    body,
                    created_at: parse_timestamp(path, &created_at)?,
                });
            }
            Ok(out)
        }
    })?;
    Ok(found.unwrap_or_default())
}

/// Lock-free WAL query returning earlier non-notice messages strictly before
/// `before_seq` in newest-first order for [`instrukt_connector::Connector::capture`].
pub fn earlier_messages_before(
    home: &Home,
    conversation_id: &str,
    before_seq: i64,
    limit: usize,
) -> Result<Vec<StoredMessage>, WebsiteStoreError> {
    let capped = limit.clamp(1, HISTORY_REPLAY_LIMIT) as i64;
    let helpdesk = HelpdeskStore::new(home);
    let found = helpdesk.read(|conn, path| {
        let mut stmt = conn
            .prepare(
                "SELECT seq, author, client_id, body, created_at
                 FROM website_chat_messages
                 WHERE conversation = ?1 AND seq < ?2 AND author != 'notice'
                 ORDER BY seq DESC
                 LIMIT ?3",
            )
            .map_err(state::sql(path))?;
        let rows = stmt
            .query_map(params![conversation_id, before_seq, capped], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(state::sql(path))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(state::sql(path))?;
        let mut out = Vec::with_capacity(rows.len());
        for (seq, author, client_id, body, created_at) in rows {
            out.push(StoredMessage {
                seq,
                conversation: conversation_id.to_owned(),
                author: parse_author(path, &author)?,
                client_id,
                body,
                created_at: parse_timestamp(path, &created_at)?,
            });
        }
        Ok(out)
    })?;
    Ok(found.unwrap_or_default())
}

/// Prunes idle website chat conversations older than [`IDLE_CONVERSATION_RETENTION`]
/// from `state/helpdesk.db`, reclaiming freelist/WAL pages whenever rows are deleted.
/// Invoked from the runner's `maintain_conversations` home (never a feature-owned timer).
pub fn prune_idle_conversations(home: &Home, now: Timestamp) -> Result<usize, WebsiteStoreError> {
    if !home.helpdesk_db_file().exists() {
        return Ok(0);
    }
    let cutoff = now
        .checked_sub(IDLE_CONVERSATION_RETENTION)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_string();
    let helpdesk = HelpdeskStore::new(home);
    let (deleted, _) = helpdesk.write_and_reclaim(|tx| {
        let path = state::db_path(tx);
        let count = tx
            .execute(
                "DELETE FROM website_chat_conversations WHERE last_seen_at < ?1",
                params![cutoff],
            )
            .map_err(state::sql(&path))?;
        Ok((count, count > 0))
    })?;
    Ok(deleted)
}

/// Revokes all active visitor tokens for connectors/companies no longer declared
/// in `configured_json` (`[[company, connector_or_null], ...]`), deleting matching
/// rows from `state/helpdesk.db` with `VACUUM` + WAL reclamation.
pub fn prune_removed_connector_conversations(
    home: &Home,
    configured_json: &str,
) -> Result<usize, StateError> {
    if !home.helpdesk_db_file().exists() {
        return Ok(0);
    }
    let helpdesk = HelpdeskStore::new(home);
    let absent = "NOT EXISTS(SELECT 1 FROM json_each(?1) WHERE value->>0=company AND (value->>1 IS NULL OR value->>1=connector))";
    let needs_work = helpdesk
        .read(|conn, path| {
            conn.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM website_chat_conversations WHERE {absent})"),
                [configured_json],
                |row| row.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false);
    if !needs_work {
        return Ok(0);
    }
    let (deleted, _) = helpdesk.write_and_reclaim(|tx| {
        let path = state::db_path(tx);
        let count = tx
            .execute(
                &format!("DELETE FROM website_chat_conversations WHERE {absent}"),
                [configured_json],
            )
            .map_err(state::sql(&path))?;
        Ok((count, count > 0))
    })?;
    Ok(deleted)
}

/// Revokes all active visitor tokens for `(company, connector)` by deleting its
/// conversation rows from `state/helpdesk.db` (`ON DELETE CASCADE` removes
/// transcript rows and `write_and_reclaim` vacuums/truncates WAL).
pub fn revoke_connector_conversations(
    home: &Home,
    company: &str,
    connector: &str,
) -> Result<usize, WebsiteStoreError> {
    if !home.helpdesk_db_file().exists() {
        return Ok(0);
    }
    let helpdesk = HelpdeskStore::new(home);
    let (deleted, _) = helpdesk.write_and_reclaim(|tx| {
        let path = state::db_path(tx);
        let count = tx
            .execute(
                "DELETE FROM website_chat_conversations WHERE company = ?1 AND connector = ?2",
                params![company, connector],
            )
            .map_err(state::sql(&path))?;
        Ok((count, count > 0))
    })?;
    Ok(deleted)
}
