//! Durable inbound email responder state in registered `state/helpdesk.db`
//! (`project/instrukt/spec/feature/company/inbound-mail-answering`,
//! `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).
//!
//! Stores confirmed post-effect receipts (`screened_unsafe`, `skipped_automated`,
//! `drafted`, `send_pending`, `sent`) keyed by `(company, mailbox, provider_message_id)`
//! so deduplication survives responder key renames, and compact per-mailbox sweep
//! cursors keyed by `(company, mailbox)`. Never acts as a local pre-effect outbox.

use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, Row, params};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::_helpdesk_db::HelpdeskStore;
use crate::state::{self, StateError};

/// Confirmed terminal or intermediate status of one processed inbound email.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmailMessageStatus {
    /// Failed pre-jail extraction or untrusted-text screening (fail-closed; no draft, no send).
    ScreenedUnsafe,
    /// Suppressed before drafting/sending as self-originated or automated/bounce/list mail.
    SkippedAutomated,
    /// Completed draft-only reply materialized through the company's declared mailbox MCP server.
    /// Terminal: switching the responder to `send` mode later never retroactively sends it.
    Drafted,
    /// `send`-mode reply whose draft (after any configured review) is materialized
    /// and awaiting host-side MCP send confirmation on crash/transient retry.
    SendPending,
    /// Finalized draft sent through the deterministic out-of-jail host MCP step.
    Sent,
}

impl EmailMessageStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ScreenedUnsafe => "screened_unsafe",
            Self::SkippedAutomated => "skipped_automated",
            Self::Drafted => "drafted",
            Self::SendPending => "send_pending",
            Self::Sent => "sent",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "screened_unsafe" => Some(Self::ScreenedUnsafe),
            "skipped_automated" => Some(Self::SkippedAutomated),
            "drafted" => Some(Self::Drafted),
            "send_pending" => Some(Self::SendPending),
            "sent" => Some(Self::Sent),
            _ => None,
        }
    }
}

/// Persisted record for one inbound email message handled by a company responder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailResponderMessageRecord {
    pub company: ProjectSlug,
    pub responder_key: String,
    pub mailbox: String,
    pub provider_message_id: String,
    pub thread_id: String,
    pub sender_email: String,
    pub received_at: Option<String>,
    pub status: EmailMessageStatus,
    pub draft_id: Option<String>,
    pub sent_at: Option<String>,
    pub author_conversation_id: Option<String>,
    pub reviewer_conversation_id: Option<String>,
    pub review_rounds: u32,
    #[serde(default)]
    pub unresolved_findings: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Parameters for recording a confirmed drafted reply.
pub struct RecordDraftedEmail<'a> {
    pub company: &'a ProjectSlug,
    pub responder_key: &'a str,
    pub mailbox: &'a str,
    pub provider_message_id: &'a str,
    pub thread_id: &'a str,
    pub sender_email: &'a str,
    pub received_at: Option<&'a str>,
    pub draft_id: &'a str,
    pub author_conversation_id: &'a str,
    pub reviewer_conversation_id: Option<&'a str>,
    pub review_rounds: u32,
    pub unresolved_findings: &'a [String],
    /// When `true`, records `send_pending` (an authorized `send`-mode draft awaiting
    /// host-side send confirmation); when `false`, records terminal `drafted`.
    pub send_pending: bool,
    pub now: Timestamp,
}

/// Parameters for recording a fail-closed unsafe/unscreenable inbound message.
pub struct RecordUnsafeEmail<'a> {
    pub company: &'a ProjectSlug,
    pub responder_key: &'a str,
    pub mailbox: &'a str,
    pub provider_message_id: &'a str,
    pub thread_id: &'a str,
    pub sender_email: &'a str,
    pub received_at: Option<&'a str>,
    pub now: Timestamp,
}

pub(crate) fn row_to_email_message(
    path: &std::path::Path,
    row: &Row<'_>,
) -> Result<EmailResponderMessageRecord, StateError> {
    let company_raw: String = row.get(0).map_err(state::sql(path))?;
    let responder_key: String = row.get(1).map_err(state::sql(path))?;
    let mailbox: String = row.get(2).map_err(state::sql(path))?;
    let provider_message_id: String = row.get(3).map_err(state::sql(path))?;
    let thread_id: String = row.get(4).map_err(state::sql(path))?;
    let sender_email: String = row.get(5).map_err(state::sql(path))?;
    let received_at: Option<String> = row.get(6).map_err(state::sql(path))?;
    let status_raw: String = row.get(7).map_err(state::sql(path))?;
    let draft_id: Option<String> = row.get(8).map_err(state::sql(path))?;
    let sent_at: Option<String> = row.get(9).map_err(state::sql(path))?;
    let author_conversation_id: Option<String> = row.get(10).map_err(state::sql(path))?;
    let reviewer_conversation_id: Option<String> = row.get(11).map_err(state::sql(path))?;
    let review_rounds_raw: i64 = row.get(12).map_err(state::sql(path))?;
    let unresolved_json: Option<String> = row.get(13).map_err(state::sql(path))?;
    let created_at: String = row.get(14).map_err(state::sql(path))?;
    let updated_at: String = row.get(15).map_err(state::sql(path))?;

    let company = ProjectSlug::parse(&company_raw).map_err(|e| StateError::InvalidFile {
        path: path.to_path_buf(),
        message: format!("invalid company slug `{company_raw}`: {e}"),
    })?;
    let status = EmailMessageStatus::parse(&status_raw).ok_or_else(|| StateError::InvalidFile {
        path: path.to_path_buf(),
        message: format!("invalid email responder status `{status_raw}`"),
    })?;
    let unresolved_findings: Vec<String> = unresolved_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();

    Ok(EmailResponderMessageRecord {
        company,
        responder_key,
        mailbox,
        provider_message_id,
        thread_id,
        sender_email,
        received_at,
        status,
        draft_id,
        sent_at,
        author_conversation_id,
        reviewer_conversation_id,
        review_rounds: u32::try_from(review_rounds_raw).unwrap_or(0),
        unresolved_findings,
        created_at,
        updated_at,
    })
}

/// Loads an existing processed-message record for `(company, mailbox, provider_message_id)`.
pub fn load_email_responder_message(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    mailbox: &str,
    provider_message_id: &str,
) -> Result<Option<EmailResponderMessageRecord>, StateError> {
    let mailbox_norm = mailbox.trim().to_lowercase();
    let res = helpdesk.read(|conn, path| {
        let mut stmt = conn
            .prepare(
                "SELECT company, responder_key, mailbox, provider_message_id, thread_id,
                        sender_email, received_at, status, draft_id, sent_at,
                        author_conversation_id, reviewer_conversation_id, review_rounds,
                        unresolved_findings_json, created_at, updated_at
                 FROM email_responder_messages
                 WHERE company = ?1 AND mailbox = ?2
                   AND provider_message_id = ?3",
            )
            .map_err(state::sql(path))?;
        let mut rows = stmt
            .query(params![company.as_str(), mailbox_norm, provider_message_id])
            .map_err(state::sql(path))?;
        match rows.next().map_err(state::sql(path))? {
            Some(row) => row_to_email_message(path, row).map(Some),
            None => Ok(None),
        }
    })?;
    Ok(res.flatten())
}

/// Persists a fail-closed unsafe/unscreenable inbound email decision.
pub fn record_email_screened_unsafe(
    helpdesk: &HelpdeskStore,
    entry: &RecordUnsafeEmail<'_>,
) -> Result<(), StateError> {
    let mailbox_norm = entry.mailbox.trim().to_lowercase();
    let sender_norm = entry.sender_email.trim().to_lowercase();
    let now_str = entry.now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO email_responder_messages (
                 company, responder_key, mailbox, provider_message_id, thread_id,
                 sender_email, received_at, status, draft_id, sent_at,
                 author_conversation_id, reviewer_conversation_id, review_rounds,
                 unresolved_findings_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'screened_unsafe', NULL, NULL, NULL, NULL, 0, NULL, ?8, ?8)
             ON CONFLICT (company, mailbox, provider_message_id)
             DO UPDATE SET
                 responder_key = excluded.responder_key,
                 updated_at = excluded.updated_at",
            params![
                entry.company.as_str(),
                entry.responder_key,
                mailbox_norm,
                entry.provider_message_id,
                entry.thread_id,
                sender_norm,
                entry.received_at,
                now_str,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Persists a confirmed materialized draft receipt AFTER the MCP draft call succeeds.
pub fn record_email_drafted(
    helpdesk: &HelpdeskStore,
    entry: &RecordDraftedEmail<'_>,
) -> Result<(), StateError> {
    let mailbox_norm = entry.mailbox.trim().to_lowercase();
    let sender_norm = entry.sender_email.trim().to_lowercase();
    let now_str = entry.now.to_string();
    let status_str = if entry.send_pending {
        EmailMessageStatus::SendPending.as_str()
    } else {
        EmailMessageStatus::Drafted.as_str()
    };
    let findings_json = if entry.unresolved_findings.is_empty() {
        None
    } else {
        serde_json::to_string(entry.unresolved_findings).ok()
    };
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO email_responder_messages (
                 company, responder_key, mailbox, provider_message_id, thread_id,
                 sender_email, received_at, status, draft_id, sent_at,
                 author_conversation_id, reviewer_conversation_id, review_rounds,
                 unresolved_findings_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?11, ?12, ?13, ?14, ?14)
             ON CONFLICT (company, mailbox, provider_message_id)
             DO UPDATE SET
                 responder_key = excluded.responder_key,
                 status = CASE
                     WHEN email_responder_messages.status = 'sent' THEN 'sent'
                     ELSE excluded.status
                 END,
                 draft_id = excluded.draft_id,
                 author_conversation_id = excluded.author_conversation_id,
                 reviewer_conversation_id = excluded.reviewer_conversation_id,
                 review_rounds = excluded.review_rounds,
                 unresolved_findings_json = excluded.unresolved_findings_json,
                 updated_at = excluded.updated_at",
            params![
                entry.company.as_str(),
                entry.responder_key,
                mailbox_norm,
                entry.provider_message_id,
                entry.thread_id,
                sender_norm,
                entry.received_at,
                status_str,
                entry.draft_id,
                entry.author_conversation_id,
                entry.reviewer_conversation_id,
                i64::from(entry.review_rounds),
                findings_json,
                now_str,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Finalizes a `send_pending` record as terminal `drafted` when committed
/// authority was withdrawn or switched back to `draft` before sending.
pub fn record_email_draft_finalized(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    mailbox: &str,
    provider_message_id: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let mailbox_norm = mailbox.trim().to_lowercase();
    let now_str = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE email_responder_messages
             SET status = 'drafted',
                 updated_at = ?4
             WHERE company = ?1 AND mailbox = ?2
               AND provider_message_id = ?3
               AND status = 'send_pending'",
            params![company.as_str(), mailbox_norm, provider_message_id, now_str],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Persists a confirmed external send receipt AFTER the out-of-jail host MCP send succeeds.
pub fn record_email_sent(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    mailbox: &str,
    provider_message_id: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let mailbox_norm = mailbox.trim().to_lowercase();
    let now_str = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE email_responder_messages
             SET status = 'sent',
                 sent_at = COALESCE(sent_at, ?4),
                 updated_at = ?4
             WHERE company = ?1 AND mailbox = ?2
               AND provider_message_id = ?3",
            params![company.as_str(), mailbox_norm, provider_message_id, now_str],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Persists a suppressed automated/self-originated inbound email decision
/// (zero jailed turns, zero draft, zero send).
pub fn record_email_skipped_automated(
    helpdesk: &HelpdeskStore,
    entry: &RecordUnsafeEmail<'_>,
) -> Result<(), StateError> {
    let mailbox_norm = entry.mailbox.trim().to_lowercase();
    let sender_norm = entry.sender_email.trim().to_lowercase();
    let now_str = entry.now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO email_responder_messages (
                 company, responder_key, mailbox, provider_message_id, thread_id,
                 sender_email, received_at, status, draft_id, sent_at,
                 author_conversation_id, reviewer_conversation_id, review_rounds,
                 unresolved_findings_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'skipped_automated', NULL, NULL, NULL, NULL, 0, NULL, ?8, ?8)
             ON CONFLICT (company, mailbox, provider_message_id)
             DO UPDATE SET
                 responder_key = excluded.responder_key,
                 updated_at = excluded.updated_at",
            params![
                entry.company.as_str(),
                entry.responder_key,
                mailbox_norm,
                entry.provider_message_id,
                entry.thread_id,
                sender_norm,
                entry.received_at,
                now_str,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Reads the last saved sweep cursor for `(company, mailbox)`.
pub fn load_email_responder_cursor(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    mailbox: &str,
) -> Result<Option<String>, StateError> {
    let mailbox_norm = mailbox.trim().to_lowercase();
    let res = helpdesk.read(|conn, path| {
        conn.query_row(
            "SELECT cursor FROM email_responder_cursors
             WHERE company = ?1 AND mailbox = ?2",
            params![company.as_str(), mailbox_norm],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(state::sql(path))
    })?;
    Ok(res.flatten())
}

/// Persists the latest sweep cursor for `(company, mailbox)`.
pub fn save_email_responder_cursor(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    mailbox: &str,
    cursor: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let mailbox_norm = mailbox.trim().to_lowercase();
    let now_str = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO email_responder_cursors (company, mailbox, cursor, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (company, mailbox)
             DO UPDATE SET cursor = excluded.cursor, updated_at = excluded.updated_at",
            params![company.as_str(), mailbox_norm, cursor, now_str],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}
