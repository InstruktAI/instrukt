//! Dedicated SQLite help-desk store `state/helpdesk.db`
//! (`project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`,
//! `project/instrukt/spec/feature/runner/procedure-isolation`):
//! one SQLite file in WAL mode, serialized under `state/helpdesk.lock`, with
//! `PRAGMA secure_delete = ON` on every write connection and crash-safe
//! `VACUUM` + `PRAGMA wal_checkpoint(TRUNCATE)` reclamation after deletions.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{Connection, Transaction, params};
use instrukt_core::state_db::{
    Migration, Schema, StateDbError, Store, StoreDb, StoreError, StoreLock,
};

use crate::state::StateError;

/// Store name reported in [`StoreError`] messages.
const HELPDESK_STORE: &str = "the helpdesk store";

/// Exclusive advisory lock wait for help-desk writes, retention pruning, GDPR
/// erasure, and upgrade-boundary migrations.
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// First `state/instrukt.db` schema version after jailed conversation/turn/step
/// tables moved to `state/helpdesk.db`.
pub(crate) const STATE_DB_HELPDESK_SPLIT_VERSION: u32 = 68;

/// Version 1 baseline schema for `state/helpdesk.db`.
const V1: &str = r#"
CREATE TABLE helpdesk_conversations (
    id              TEXT PRIMARY KEY,
    company         TEXT NOT NULL,
    procedure_id    TEXT NOT NULL,
    principal_kind  TEXT NOT NULL CHECK (principal_kind IN ('visitor', 'customer')),
    principal_id    TEXT NOT NULL,
    verified_email  TEXT,
    status          TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'closed')),
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);
CREATE INDEX helpdesk_conversations_company_proc
    ON helpdesk_conversations (company, procedure_id, updated_at DESC);
CREATE INDEX helpdesk_conversations_company_email
    ON helpdesk_conversations (company, lower(verified_email))
    WHERE verified_email IS NOT NULL;
CREATE INDEX helpdesk_conversations_updated
    ON helpdesk_conversations (updated_at);

CREATE TABLE helpdesk_turns (
    id              TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES helpdesk_conversations(id) ON DELETE CASCADE,
    ordinal         INTEGER NOT NULL,
    request_id      TEXT NOT NULL,
    verified_email  TEXT,
    input_text      TEXT NOT NULL,
    reply_text      TEXT,
    provider        TEXT,
    model           TEXT,
    status          TEXT NOT NULL CHECK (status IN ('running', 'completed', 'failed')),
    error_summary   TEXT,
    created_at      TEXT NOT NULL,
    completed_at    TEXT,
    UNIQUE (conversation_id, ordinal),
    UNIQUE (conversation_id, request_id)
);
CREATE INDEX helpdesk_turns_email
    ON helpdesk_turns (lower(verified_email))
    WHERE verified_email IS NOT NULL;
CREATE INDEX helpdesk_turns_status_created
    ON helpdesk_turns (status, created_at);

CREATE TABLE helpdesk_steps (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id TEXT NOT NULL REFERENCES helpdesk_conversations(id) ON DELETE CASCADE,
    turn_id         TEXT NOT NULL REFERENCES helpdesk_turns(id) ON DELETE CASCADE,
    attempt         INTEGER NOT NULL,
    ordinal         INTEGER NOT NULL,
    company         TEXT NOT NULL,
    procedure_id    TEXT NOT NULL,
    verified_email  TEXT,
    provider        TEXT NOT NULL,
    model           TEXT NOT NULL,
    tool_kind       TEXT NOT NULL,
    tool_target     TEXT NOT NULL,
    arguments_json  TEXT NOT NULL,
    decision        TEXT NOT NULL CHECK (decision IN ('allowed', 'refused')),
    outcome         TEXT NOT NULL CHECK (outcome IN ('pending', 'succeeded', 'failed', 'refused')),
    result_text     TEXT,
    created_at      TEXT NOT NULL,
    completed_at    TEXT
);
CREATE INDEX helpdesk_steps_turn_order
    ON helpdesk_steps (turn_id, attempt, ordinal);
CREATE INDEX helpdesk_steps_audit_lookup
    ON helpdesk_steps (company, procedure_id, created_at DESC);
CREATE INDEX helpdesk_steps_company_email
    ON helpdesk_steps (company, lower(verified_email))
    WHERE verified_email IS NOT NULL;
CREATE INDEX helpdesk_steps_created
    ON helpdesk_steps (created_at);

CREATE TABLE helpdesk_reclaim (
    id INTEGER PRIMARY KEY CHECK (id = 1)
);
"#;

/// Version 2 migration for `state/helpdesk.db`: website chat visitor sessions
/// and ordered transcript messages (`project/instrukt/spec/feature/company/embedded-chat`,
/// `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).
const V2_WEBSITE_CHAT: &str = r#"
CREATE TABLE website_chat_conversations (
    id            TEXT PRIMARY KEY,
    company       TEXT NOT NULL,
    connector     TEXT NOT NULL,
    token_hash    BLOB NOT NULL UNIQUE,
    origin        TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    last_seen_at  TEXT NOT NULL
);
CREATE INDEX website_chat_conversations_scope
    ON website_chat_conversations (company, connector, last_seen_at);

CREATE TABLE website_chat_messages (
    seq           INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation  TEXT NOT NULL REFERENCES website_chat_conversations(id) ON DELETE CASCADE,
    author        TEXT NOT NULL CHECK (author IN ('visitor', 'agent', 'notice')),
    client_id     TEXT,
    body          TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    UNIQUE (conversation, client_id)
);
CREATE INDEX website_chat_messages_conversation_seq
    ON website_chat_messages (conversation, seq);
"#;

/// Version 3 migration for `state/helpdesk.db`: channel-neutral public visitor
/// assistance tables (channels/email-wall state, single-use hashed verification
/// tokens, target-email throttles, cross-channel UTC daily AI turn counts, and
/// idempotent inbound message deduplication).
const V3_VISITOR_ASSISTANCE: &str = r#"
CREATE TABLE helpdesk_channels (
    channel_ref               TEXT PRIMARY KEY,
    company                   TEXT NOT NULL,
    connector                 TEXT NOT NULL,
    conversation              TEXT NOT NULL,
    sender_id                 TEXT NOT NULL,
    sender_display            TEXT,
    reply_context_json        TEXT,
    state                     TEXT NOT NULL CHECK (state IN (
        'greeted', 'awaiting_verification', 'awaiting_human', 'verified', 'handed_over'
    )),
    verified_email            TEXT,
    verified_at               TEXT,
    customer_id               TEXT,
    customer_summary          TEXT,
    jailed_conversation_id    TEXT REFERENCES helpdesk_conversations(id) ON DELETE SET NULL,
    pending_opening_text      TEXT,
    opening_turn_status       TEXT NOT NULL DEFAULT 'none' CHECK (opening_turn_status IN ('none', 'pending', 'completed')),
    opening_request_id        TEXT,
    handover_reason           TEXT,
    handover_turn_id          TEXT,
    last_owner_notified_at    TEXT,
    last_verification_sent_at TEXT,
    verification_window_start TEXT,
    verification_window_count INTEGER NOT NULL DEFAULT 0,
    created_at                TEXT NOT NULL,
    updated_at                TEXT NOT NULL,
    UNIQUE (company, connector, conversation, sender_id)
);
CREATE INDEX helpdesk_channels_company_email
    ON helpdesk_channels (company, lower(verified_email))
    WHERE verified_email IS NOT NULL;
CREATE INDEX helpdesk_channels_company_updated
    ON helpdesk_channels (company, updated_at);
CREATE INDEX helpdesk_channels_verified_at
    ON helpdesk_channels (company, verified_at)
    WHERE verified_at IS NOT NULL;
CREATE INDEX helpdesk_channels_opening_pending
    ON helpdesk_channels (opening_turn_status)
    WHERE opening_turn_status = 'pending';

CREATE TABLE helpdesk_verification_tokens (
    challenge_id  TEXT PRIMARY KEY,
    token_hash    TEXT NOT NULL UNIQUE,
    company       TEXT NOT NULL,
    connector     TEXT NOT NULL,
    conversation  TEXT NOT NULL,
    sender_id     TEXT NOT NULL,
    email         TEXT NOT NULL,
    expires_at    TEXT NOT NULL,
    consumed_at   TEXT,
    created_at    TEXT NOT NULL
);
CREATE INDEX helpdesk_verification_tokens_channel
    ON helpdesk_verification_tokens (company, connector, conversation, sender_id);
CREATE INDEX helpdesk_verification_tokens_company_email
    ON helpdesk_verification_tokens (company, lower(email));
CREATE INDEX helpdesk_verification_tokens_expires
    ON helpdesk_verification_tokens (expires_at);

CREATE TABLE helpdesk_email_throttles (
    company       TEXT NOT NULL,
    email         TEXT NOT NULL,
    window_start  TEXT NOT NULL,
    send_count    INTEGER NOT NULL,
    last_sent_at  TEXT NOT NULL,
    PRIMARY KEY (company, email)
);

CREATE TABLE helpdesk_daily_usage (
    company        TEXT NOT NULL,
    verified_email TEXT NOT NULL,
    utc_day        TEXT NOT NULL,
    turn_count     INTEGER NOT NULL,
    updated_at     TEXT NOT NULL,
    PRIMARY KEY (company, verified_email, utc_day)
);
CREATE INDEX helpdesk_daily_usage_day
    ON helpdesk_daily_usage (utc_day);

CREATE TABLE helpdesk_processed_messages (
    company      TEXT NOT NULL,
    connector    TEXT NOT NULL,
    conversation TEXT NOT NULL,
    message_id   TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    PRIMARY KEY (company, connector, conversation, message_id)
);
CREATE INDEX helpdesk_processed_messages_created
    ON helpdesk_processed_messages (created_at);
"#;

/// Version 4 migration for `state/helpdesk.db`: inbound email responder
/// confirmed post-effect message records and per-responder sweep cursors
/// (`project/instrukt/spec/feature/company/inbound-mail-answering`,
/// `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).
const V4_EMAIL_RESPONDER: &str = r#"
CREATE TABLE email_responder_messages (
    company                  TEXT NOT NULL,
    responder_key            TEXT NOT NULL,
    mailbox                  TEXT NOT NULL,
    provider_message_id      TEXT NOT NULL,
    thread_id                TEXT NOT NULL,
    sender_email             TEXT NOT NULL,
    received_at              TEXT,
    status                   TEXT NOT NULL CHECK (status IN ('screened_unsafe', 'skipped_automated', 'drafted', 'sent')),
    draft_id                 TEXT,
    sent_at                  TEXT,
    author_conversation_id   TEXT REFERENCES helpdesk_conversations(id) ON DELETE SET NULL,
    reviewer_conversation_id TEXT REFERENCES helpdesk_conversations(id) ON DELETE SET NULL,
    review_rounds            INTEGER NOT NULL DEFAULT 0,
    unresolved_findings_json TEXT,
    created_at               TEXT NOT NULL,
    updated_at               TEXT NOT NULL,
    PRIMARY KEY (company, responder_key, mailbox, provider_message_id)
);
CREATE INDEX email_responder_messages_company_sender
    ON email_responder_messages (company, lower(sender_email));
CREATE INDEX email_responder_messages_company_updated
    ON email_responder_messages (company, updated_at);

CREATE TABLE email_responder_cursors (
    company       TEXT NOT NULL,
    responder_key TEXT NOT NULL,
    cursor        TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    PRIMARY KEY (company, responder_key)
);
"#;

const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: V1,
    migrations: &[
        Migration::Sql(V2_WEBSITE_CHAT),
        Migration::Sql(V3_VISITOR_ASSISTANCE),
        Migration::Sql(V4_EMAIL_RESPONDER),
    ],
};

/// Descriptor for `state/helpdesk.db` used by runtime reads/writes,
/// `instrukt install`, and `instrukt install --check`.
pub fn helpdesk_store(home: &Home) -> Store {
    Store {
        name: HELPDESK_STORE,
        file: home.helpdesk_db_file(),
        lock: StoreLock::Exclusive(home.helpdesk_lock_file(), LOCK_TIMEOUT),
        schema: SCHEMA,
    }
}

/// Typed read/write handle over `state/helpdesk.db` that never takes
/// `state/writer.lock` and always enables `PRAGMA secure_delete = ON` on
/// write connections.
#[derive(Debug, Clone)]
pub struct HelpdeskStore {
    home: Home,
}

impl HelpdeskStore {
    pub fn new(home: &Home) -> Self {
        Self { home: home.clone() }
    }

    /// Refuses help-desk operations while `state/instrukt.db` is still behind
    /// schema v68 so pre-migration rows cannot be erased and re-copied on
    /// migration retry.
    fn guard_state_db_current(&self) -> Result<(), StateError> {
        let primary = Store::state(&self.home);
        match primary.pending() {
            Ok(Some((found, known))) if found < STATE_DB_HELPDESK_SPLIT_VERSION => {
                Err(StateError::Db(StateDbError::Behind {
                    path: primary.file,
                    found,
                    known,
                }))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(err.into()),
        }
    }

    fn open_write(&self) -> Result<StoreDb, StateError> {
        self.guard_state_db_current()?;
        let mut db = StoreDb::open(&helpdesk_store(&self.home))?;
        db.enable_secure_delete()?;
        Ok(db)
    }

    /// Runs `change` in one IMMEDIATE write transaction under `state/helpdesk.lock`
    /// with `PRAGMA secure_delete = ON` and `PRAGMA foreign_keys = ON`.
    pub fn write<T>(
        &self,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, StateError>,
    ) -> Result<T, StateError> {
        let mut db = self.open_write()?;
        db.write(change)
    }

    /// Runs a potentially deleting transaction; whenever `change` reports that
    /// rows were deleted (`true`), records `helpdesk_reclaim` in the same
    /// transaction and then runs `VACUUM` + `PRAGMA wal_checkpoint(TRUNCATE)`
    /// (also finishing any previously pending `helpdesk_reclaim` marker) so
    /// erased personal data does not linger in freelist or WAL pages.
    pub fn write_and_reclaim<T>(
        &self,
        change: impl FnOnce(&Transaction<'_>) -> Result<(T, bool), StateError>,
    ) -> Result<(T, bool), StateError> {
        let mut db = self.open_write()?;
        let path = db.path().to_path_buf();
        let (value, deleted) = db.write(|tx| -> Result<(T, bool), StateError> {
            let (value, deleted) = change(tx)?;
            if deleted {
                tx.execute("INSERT OR IGNORE INTO helpdesk_reclaim (id) VALUES (1)", [])
                    .map_err(crate::state::sql(&path))?;
            }
            Ok((value, deleted))
        })?;
        let reclaimed = finish_pending_reclaim(&mut db)?;
        Ok((value, reclaimed || deleted))
    }

    /// Runs a read-only query against `state/helpdesk.db` without acquiring
    /// any lock. Returns `Ok(None)` when `state/helpdesk.db` does not exist yet.
    pub fn read<T>(
        &self,
        query: impl FnOnce(&Connection, &Path) -> Result<T, StateError>,
    ) -> Result<Option<T>, StateError> {
        self.guard_state_db_current()?;
        let descriptor = helpdesk_store(&self.home);
        let Some(conn) = descriptor.read(self.home.opening().store_access())? else {
            return Ok(None);
        };
        query(&conn, &descriptor.file).map(Some)
    }

    /// Runs a multi-statement read-only query inside one `BEGIN DEFERRED`
    /// snapshot transaction so exported rows across tables are mutually
    /// consistent without acquiring `state/helpdesk.lock`.
    pub(crate) fn read_snapshot<T>(
        &self,
        query: impl FnOnce(&Connection, &Path) -> Result<T, StateError>,
    ) -> Result<Option<T>, StateError> {
        self.guard_state_db_current()?;
        let descriptor = helpdesk_store(&self.home);
        let Some(conn) = descriptor.read(self.home.opening().store_access())? else {
            return Ok(None);
        };
        conn.execute_batch("BEGIN DEFERRED")
            .map_err(crate::state::sql(&descriptor.file))?;
        let outcome = query(&conn, &descriptor.file);
        let _ = conn.execute_batch("ROLLBACK");
        outcome.map(Some)
    }

    /// Finishes any pending `helpdesk_reclaim` marker on an existing store
    /// without creating the file if absent.
    pub(crate) fn finish_reclaim_if_exists(&self) -> Result<bool, StateError> {
        self.guard_state_db_current()?;
        if !self.home.helpdesk_db_file().exists() {
            return Ok(false);
        }
        let mut db = self.open_write()?;
        finish_pending_reclaim(&mut db)
    }
}

fn finish_pending_reclaim(db: &mut StoreDb) -> Result<bool, StateError> {
    let path = db.path().to_path_buf();
    let pending: bool = db
        .conn()
        .query_row("SELECT EXISTS(SELECT 1 FROM helpdesk_reclaim)", [], |r| {
            r.get(0)
        })
        .map_err(crate::state::sql(&path))?;
    if !pending {
        return Ok(false);
    }
    let truncated = db.reclaim_and_truncate()?;
    if truncated {
        db.write(|tx| -> Result<(), StateError> {
            tx.execute("DELETE FROM helpdesk_reclaim", [])
                .map_err(crate::state::sql(&path))?;
            Ok(())
        })?;
        // Truncate the tiny WAL frame generated by clearing `helpdesk_reclaim`.
        let _ = db.checkpoint_truncate()?;
    }
    Ok(true)
}

/// Copies any pre-v68 `jailed_conversations`, `jailed_turns`, and `jailed_steps`
/// rows out of `state/instrukt.db` into `state/helpdesk.db`, verifying every
/// copied primary key before returning so the caller can safely run schema v68
/// (`DROP TABLE`) on `state/instrukt.db`.
///
/// Caller MUST hold `state/writer.lock` across this call and the subsequent
/// `StoreDb::open_migrating(&Store::state(home))` (lock order: `writer.lock` →
/// `helpdesk.lock`). Leaves `state/helpdesk.db` uncreated when no rows exist.
pub(crate) fn copy_legacy_jailed_rows_from_state_db(home: &Home) -> Result<usize, StoreError> {
    let primary = Store::state(home);
    let Some(source_conn) =
        primary.read_as_found(instrukt_core::home::StoreAccess::RecoverRollback)?
    else {
        return Ok(0);
    };
    let source_path = primary.file.clone();
    let src_err = |source| StoreError::Sqlite {
        store: primary.name,
        path: source_path.clone(),
        source,
    };

    let has_table = |name: &str| -> Result<bool, StoreError> {
        source_conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                params![name],
                |r| r.get(0),
            )
            .map_err(src_err)
    };
    if !has_table("jailed_conversations")? {
        return Ok(0);
    }

    type ConvRow = (
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
        String,
    );
    type TurnRow = (
        String,
        String,
        i64,
        String,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        String,
        Option<String>,
    );
    type StepRow = (
        i64,
        String,
        String,
        i64,
        i64,
        String,
        String,
        Option<String>,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        Option<String>,
    );

    let conversations: Vec<ConvRow> = {
        let mut stmt = source_conn
            .prepare(
                "SELECT id, company, procedure_id, principal_kind, principal_id,
                        verified_email, status, created_at, updated_at
                 FROM jailed_conversations",
            )
            .map_err(src_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            })
            .map_err(src_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(src_err)?
    };

    let turns: Vec<TurnRow> = if has_table("jailed_turns")? {
        let mut stmt = source_conn
            .prepare(
                "SELECT id, conversation_id, ordinal, request_id, verified_email,
                        input_text, reply_text, provider, model, status, error_summary,
                        created_at, completed_at
                 FROM jailed_turns",
            )
            .map_err(src_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ))
            })
            .map_err(src_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(src_err)?
    } else {
        Vec::new()
    };

    let steps: Vec<StepRow> = if has_table("jailed_steps")? {
        let mut stmt = source_conn
            .prepare(
                "SELECT id, conversation_id, turn_id, attempt, ordinal, company, procedure_id,
                        verified_email, provider, model, tool_kind, tool_target, arguments_json,
                        decision, outcome, result_text, created_at, completed_at
                 FROM jailed_steps",
            )
            .map_err(src_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                    r.get(14)?,
                    r.get(15)?,
                    r.get(16)?,
                    r.get(17)?,
                ))
            })
            .map_err(src_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(src_err)?
    } else {
        Vec::new()
    };

    drop(source_conn);

    if conversations.is_empty() && turns.is_empty() && steps.is_empty() {
        return Ok(0);
    }

    let dest_descriptor = helpdesk_store(home);
    let mut dest = StoreDb::open_migrating(&dest_descriptor)?;
    dest.enable_secure_delete()?;
    let dest_path = dest.path().to_path_buf();
    let dst_err = |source| StoreError::Sqlite {
        store: HELPDESK_STORE,
        path: dest_path.clone(),
        source,
    };

    dest.write(|tx| -> Result<(), StoreError> {
        for c in &conversations {
            tx.execute(
                "INSERT OR IGNORE INTO helpdesk_conversations
                     (id, company, procedure_id, principal_kind, principal_id,
                      verified_email, status, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![c.0, c.1, c.2, c.3, c.4, c.5, c.6, c.7, c.8],
            )
            .map_err(dst_err)?;
        }
        for t in &turns {
            tx.execute(
                "INSERT OR IGNORE INTO helpdesk_turns
                     (id, conversation_id, ordinal, request_id, verified_email,
                      input_text, reply_text, provider, model, status, error_summary,
                      created_at, completed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    t.0, t.1, t.2, t.3, t.4, t.5, t.6, t.7, t.8, t.9, t.10, t.11, t.12
                ],
            )
            .map_err(dst_err)?;
        }
        for s in &steps {
            tx.execute(
                "INSERT OR IGNORE INTO helpdesk_steps
                     (id, conversation_id, turn_id, attempt, ordinal, company, procedure_id,
                      verified_email, provider, model, tool_kind, tool_target, arguments_json,
                      decision, outcome, result_text, created_at, completed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
                params![
                    s.0, s.1, s.2, s.3, s.4, s.5, s.6, s.7, s.8, s.9, s.10, s.11, s.12, s.13,
                    s.14, s.15, s.16, s.17
                ],
            )
            .map_err(dst_err)?;
        }
        Ok(())
    })?;

    // Verify every single source primary key is present in `state/helpdesk.db`
    // before the caller drops the legacy tables from `state/instrukt.db`.
    let dest_conv_ids: BTreeSet<String> = {
        let mut stmt = dest
            .conn()
            .prepare("SELECT id FROM helpdesk_conversations")
            .map_err(dst_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(dst_err)?;
        rows.collect::<Result<BTreeSet<_>, _>>().map_err(dst_err)?
    };
    for c in &conversations {
        if !dest_conv_ids.contains(&c.0) {
            return Err(StoreError::Invalid {
                store: HELPDESK_STORE,
                path: dest_path,
                message: format!(
                    "verification failed after copying jailed_conversations: missing id `{}`",
                    c.0
                ),
            });
        }
    }

    let dest_turn_ids: BTreeSet<String> = {
        let mut stmt = dest
            .conn()
            .prepare("SELECT id FROM helpdesk_turns")
            .map_err(dst_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(dst_err)?;
        rows.collect::<Result<BTreeSet<_>, _>>().map_err(dst_err)?
    };
    for t in &turns {
        if !dest_turn_ids.contains(&t.0) {
            return Err(StoreError::Invalid {
                store: HELPDESK_STORE,
                path: dest_path,
                message: format!(
                    "verification failed after copying jailed_turns: missing id `{}`",
                    t.0
                ),
            });
        }
    }

    let dest_step_ids: BTreeSet<i64> = {
        let mut stmt = dest
            .conn()
            .prepare("SELECT id FROM helpdesk_steps")
            .map_err(dst_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(dst_err)?;
        rows.collect::<Result<BTreeSet<_>, _>>().map_err(dst_err)?
    };
    for s in &steps {
        if !dest_step_ids.contains(&s.0) {
            return Err(StoreError::Invalid {
                store: HELPDESK_STORE,
                path: dest_path,
                message: format!(
                    "verification failed after copying jailed_steps: missing id `{}`",
                    s.0
                ),
            });
        }
    }

    let total = conversations.len() + turns.len() + steps.len();
    tracing::info!(
        event = "helpdesk_legacy_rows_migrated",
        conversations = conversations.len(),
        turns = turns.len(),
        steps = steps.len(),
        "copied and verified pre-v68 jailed rows from state/instrukt.db into state/helpdesk.db"
    );
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::fsx;

    #[test]
    fn migration_v1_to_v2_adds_website_chat_tables_with_cascade_and_constraints() {
        let dir = fsx::temp_dir(&tempfile::Builder::new()).expect("temp dir");
        let home = Home::at_user_home(dir.path().to_path_buf());
        fsx::create_dir_all(home.state_dir()).expect("state dir");
        fsx::create_dir_all(home.locks_dir()).expect("locks dir");

        // Seed a v1 state/helpdesk.db file and migrate it via StoreDb::open_migrating.
        let v1_store = Store {
            name: HELPDESK_STORE,
            file: home.helpdesk_db_file(),
            lock: StoreLock::Exclusive(home.helpdesk_lock_file(), LOCK_TIMEOUT),
            schema: Schema {
                baseline: Schema::baseline(1),
                create: V1,
                migrations: &[],
            },
        };
        drop(StoreDb::open(&v1_store).expect("create v1 helpdesk.db"));
        let store = helpdesk_store(&home);
        assert_eq!(store.stored_schema().expect("schema"), Some(1));

        let db = StoreDb::open_migrating(&store).expect("migrate v1 -> current");
        assert_eq!(
            store.stored_schema().expect("schema"),
            Some(store.schema.version())
        );

        let conn = db.conn();
        conn.execute(
            "INSERT INTO website_chat_conversations (id, company, connector, token_hash, origin, created_at, last_seen_at)
             VALUES ('c1', 'acme', 'website', X'0102', 'https://example.com', '2026-12-21T00:00:00Z', '2026-12-21T00:00:00Z')",
            [],
        )
        .expect("insert conversation");
        conn.execute(
            "INSERT INTO website_chat_messages (conversation, author, client_id, body, created_at)
             VALUES ('c1', 'visitor', 'm1', 'hello', '2026-12-21T00:00:00Z')",
            [],
        )
        .expect("insert message");
        assert!(
            conn.execute(
                "INSERT INTO website_chat_messages (conversation, author, client_id, body, created_at)
                 VALUES ('c1', 'visitor', 'm1', 'dup', '2026-12-21T00:00:01Z')",
                [],
            )
            .is_err()
        );
        assert!(
            conn.execute(
                "INSERT INTO website_chat_messages (conversation, author, client_id, body, created_at)
                 VALUES ('c1', 'bogus', NULL, 'bad', '2026-12-21T00:00:02Z')",
                [],
            )
            .is_err()
        );
        conn.execute("DELETE FROM website_chat_conversations WHERE id = 'c1'", [])
            .expect("delete conversation");
        let remaining: i64 = conn
            .query_row("SELECT count(*) FROM website_chat_messages", [], |r| {
                r.get(0)
            })
            .expect("count messages");
        assert_eq!(remaining, 0);
    }
}
