//! GDPR export/erasure, tiered automatic retention pruning, bounded history
//! replay, and startup/periodic maintenance for `state/helpdesk.db`
//! (`project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`,
//! `project/instrukt/spec/feature/company/visitor-assistance`).

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::config::{Admitted, HelpdeskRetentionConfig};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::_container::{HistoryEntry, ReapReport, reap_orphaned_containers};
use super::_email_responder_store::{EmailResponderMessageRecord, row_to_email_message};
use super::_helpdesk_db::HelpdeskStore;
use super::_store::{
    JailedConversationRecord, JailedStepRecord, JailedTurnRecord, parse_conversation, parse_step,
    row_to_raw_conversation, row_to_raw_step, row_to_turn,
};
use super::_visitor::{DailyUsageRecord, HelpdeskChannelRecord, row_to_channel, utc_day_string};
use crate::state::{self, StateError};

/// Maximum age a `running` help-desk turn may remain without completion before
/// periodic maintenance marks it failed so crashed turns do not wedge retries.
const STALE_RUNNING_TURN_AGE: SignedDuration = SignedDuration::from_secs(20 * 60);

/// Maximum inactivity retention for unverified email-less channels (e.g. a
/// visitor who only asked for a human and never supplied an email address).
const UNVERIFIED_CHANNEL_MAX_RETENTION: SignedDuration =
    SignedDuration::from_secs(7 * 24 * 60 * 60);

/// Retention for short-lived operational throttle & deduplication markers.
const TOKEN_AND_THROTTLE_RETENTION: SignedDuration = SignedDuration::from_secs(24 * 60 * 60);
const PROCESSED_MESSAGE_RETENTION: SignedDuration = SignedDuration::from_secs(7 * 24 * 60 * 60);
const DAILY_USAGE_RETENTION: SignedDuration = SignedDuration::from_secs(2 * 24 * 60 * 60);

/// Exported website chat conversation metadata from `website_chat_conversations`
/// (never includes the bearer `token_hash` credential).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsiteChatConversationExport {
    pub id: String,
    pub company: ProjectSlug,
    pub connector: String,
    pub origin: String,
    pub created_at: String,
    pub last_seen_at: String,
}

/// Exported website chat transcript message from `website_chat_messages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsiteChatMessageExport {
    pub seq: i64,
    pub conversation: String,
    pub author: String,
    pub client_id: Option<String>,
    pub body: String,
    pub created_at: String,
}

/// GDPR right-of-access export payload for one `(company, email)` across
/// `state/helpdesk.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpdeskExport {
    pub company: ProjectSlug,
    pub email: String,
    pub conversations: Vec<JailedConversationRecord>,
    pub turns: Vec<JailedTurnRecord>,
    pub steps: Vec<JailedStepRecord>,
    #[serde(default)]
    pub channels: Vec<HelpdeskChannelRecord>,
    #[serde(default)]
    pub daily_usage: Vec<DailyUsageRecord>,
    #[serde(default)]
    pub website_conversations: Vec<WebsiteChatConversationExport>,
    #[serde(default)]
    pub website_messages: Vec<WebsiteChatMessageExport>,
    #[serde(default)]
    pub email_responder_messages: Vec<EmailResponderMessageRecord>,
}

/// Outcome of an atomic GDPR right-to-erasure deletion in `state/helpdesk.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpdeskEraseReport {
    pub company: ProjectSlug,
    pub email: String,
    pub conversations_deleted: usize,
    pub turns_deleted: usize,
    pub steps_deleted: usize,
    #[serde(default)]
    pub channels_deleted: usize,
    #[serde(default)]
    pub tokens_deleted: usize,
    #[serde(default)]
    pub daily_usage_deleted: usize,
    #[serde(default)]
    pub website_conversations_deleted: usize,
    #[serde(default)]
    pub website_messages_deleted: usize,
    #[serde(default)]
    pub processed_messages_deleted: usize,
    #[serde(default)]
    pub email_responder_messages_deleted: usize,
    pub erased_conversation_ids: Vec<String>,
    pub vacuumed: bool,
}

/// Outcome of one periodic retention maintenance sweep over `state/helpdesk.db`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpdeskRetentionReport {
    pub steps_pruned: usize,
    pub conversations_pruned: usize,
    pub channels_pruned: usize,
    pub tokens_pruned: usize,
    pub stale_turns_failed: usize,
    pub vacuumed: bool,
}

/// Validates and normalizes an email address for GDPR lookup/erasure:
/// trims whitespace, lowercases ASCII/Unicode, and refuses empty, control,
/// whitespace-bearing, or malformed addresses without folding provider-specific
/// dots or plus tags.
pub fn normalize_email(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(
            "email address must be non-empty and contain no whitespace or control characters"
                .into(),
        );
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return Err("email address must contain `@` with local and domain parts".into());
    };
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return Err("email address must have valid non-empty local and domain parts".into());
    }
    Ok(trimmed.to_lowercase())
}

/// Reads all conversations, turns, audited tool steps, verified channels, and
/// daily usage matching `(company, lower(verified_email))` from one consistent
/// read-only snapshot transaction of `state/helpdesk.db`.
pub(crate) fn export_for_email(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    normalized_email: &str,
) -> Result<HelpdeskExport, StateError> {
    let result = helpdesk.read_snapshot(|conn, path| {
        let mut conv_ids = BTreeSet::new();

        for sql in [
            "SELECT id FROM helpdesk_conversations
             WHERE company = ?1 AND lower(verified_email) = ?2",
            "SELECT DISTINCT t.conversation_id
             FROM helpdesk_turns t
             JOIN helpdesk_conversations c ON c.id = t.conversation_id
             WHERE c.company = ?1 AND lower(t.verified_email) = ?2",
            "SELECT DISTINCT conversation_id
             FROM helpdesk_steps
             WHERE company = ?1 AND lower(verified_email) = ?2",
            "SELECT DISTINCT jailed_conversation_id
             FROM helpdesk_channels
             WHERE company = ?1 AND lower(verified_email) = ?2
               AND jailed_conversation_id IS NOT NULL",
            "SELECT DISTINCT author_conversation_id
             FROM email_responder_messages
             WHERE company = ?1 AND lower(sender_email) = ?2
               AND author_conversation_id IS NOT NULL",
            "SELECT DISTINCT reviewer_conversation_id
             FROM email_responder_messages
             WHERE company = ?1 AND lower(sender_email) = ?2
               AND reviewer_conversation_id IS NOT NULL",
        ] {
            let mut stmt = conn.prepare(sql).map_err(state::sql(path))?;
            let ids = stmt
                .query_map(params![company.as_str(), normalized_email], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(state::sql(path))?;
            for id in ids {
                conv_ids.insert(id.map_err(state::sql(path))?);
            }
        }

        let mut conversations = Vec::new();
        let mut turns = Vec::new();
        let mut steps = Vec::new();
        for cid in &conv_ids {
            if let Some(raw) = conn
                .query_row(
                    "SELECT id, company, procedure_id, principal_kind, principal_id,
                            verified_email, status, created_at, updated_at
                     FROM helpdesk_conversations
                     WHERE id = ?1",
                    params![cid],
                    row_to_raw_conversation,
                )
                .optional()
                .map_err(state::sql(path))?
            {
                conversations.push(parse_conversation(path, raw)?);
            }
            {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, conversation_id, ordinal, request_id, verified_email,
                                input_text, reply_text, provider, model, status, error_summary,
                                created_at, completed_at
                         FROM helpdesk_turns
                         WHERE conversation_id = ?1
                         ORDER BY ordinal ASC",
                    )
                    .map_err(state::sql(path))?;
                let rows = stmt
                    .query_map(params![cid], row_to_turn)
                    .map_err(state::sql(path))?;
                for row in rows {
                    turns.push(row.map_err(state::sql(path))?);
                }
            }
            {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, conversation_id, turn_id, attempt, ordinal, company, procedure_id,
                                verified_email, provider, model, tool_kind, tool_target, arguments_json,
                                decision, outcome, result_text, created_at, completed_at
                         FROM helpdesk_steps
                         WHERE conversation_id = ?1
                         ORDER BY id ASC",
                    )
                    .map_err(state::sql(path))?;
                let raw_rows = stmt
                    .query_map(params![cid], row_to_raw_step)
                    .map_err(state::sql(path))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(state::sql(path))?;
                for raw in raw_rows {
                    steps.push(parse_step(path, raw)?);
                }
            }
        }

        let mut channels = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT channel_ref, company, connector, conversation, sender_id,
                            sender_display, reply_context_json, state, verified_email, verified_at,
                            customer_id, customer_summary, jailed_conversation_id, pending_opening_text,
                            opening_turn_status, opening_request_id, handover_reason, handover_turn_id,
                            last_owner_notified_at, created_at, updated_at
                     FROM helpdesk_channels
                     WHERE company = ?1 AND lower(verified_email) = ?2
                     ORDER BY updated_at DESC",
                )
                .map_err(state::sql(path))?;
            let mut rows = stmt
                .query(params![company.as_str(), normalized_email])
                .map_err(state::sql(path))?;
            while let Some(row) = rows.next().map_err(state::sql(path))? {
                channels.push(row_to_channel(path, row)?);
            }
        }

        let mut daily_usage = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT company, verified_email, utc_day, turn_count, updated_at
                     FROM helpdesk_daily_usage
                     WHERE company = ?1 AND lower(verified_email) = ?2
                     ORDER BY utc_day ASC",
                )
                .map_err(state::sql(path))?;
            let rows = stmt
                .query_map(params![company.as_str(), normalized_email], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })
                .map_err(state::sql(path))?;
            for row in rows {
                let (c_raw, email, utc_day, count, updated_at) = row.map_err(state::sql(path))?;
                let c = ProjectSlug::parse(&c_raw).unwrap_or_else(|_| company.clone());
                daily_usage.push(DailyUsageRecord {
                    company: c,
                    verified_email: email,
                    utc_day,
                    turn_count: u32::try_from(count).unwrap_or(0),
                    updated_at,
                });
            }
        }

        let mut website_conversations = Vec::new();
        let mut website_messages = Vec::new();
        {
            // Match website chat sessions strictly by `(company, connector, id)`
            // AND canonical 1:1 website sender (`visitor:<conversation>`) so
            // pre-verification messages, email-wall notices, and subsequent
            // replies export cleanly without crossing companies or senders.
            let mut website_keys = BTreeSet::new();
            for ch in &channels {
                if ch.sender_id == format!("visitor:{}", ch.conversation) {
                    website_keys.insert((ch.connector.clone(), ch.conversation.clone()));
                }
            }
            for (conn_key, conv_key) in website_keys {
                let found: Option<(String, String, String, String, String, String)> = conn
                    .query_row(
                        "SELECT id, company, connector, origin, created_at, last_seen_at
                         FROM website_chat_conversations
                         WHERE id = ?1 AND company = ?2 AND connector = ?3",
                        params![conv_key, company.as_str(), conn_key],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(state::sql(path))?;
                let Some((id, c_raw, connector, origin, created_at, last_seen_at)) = found else {
                    continue;
                };
                let c = ProjectSlug::parse(&c_raw).unwrap_or_else(|_| company.clone());
                website_conversations.push(WebsiteChatConversationExport {
                    id: id.clone(),
                    company: c,
                    connector,
                    origin,
                    created_at,
                    last_seen_at,
                });
                let mut stmt = conn
                    .prepare(
                        "SELECT seq, conversation, author, client_id, body, created_at
                         FROM website_chat_messages
                         WHERE conversation = ?1
                         ORDER BY seq ASC",
                    )
                    .map_err(state::sql(path))?;
                let msg_rows = stmt
                    .query_map(params![id], |r| {
                        Ok(WebsiteChatMessageExport {
                            seq: r.get(0)?,
                            conversation: r.get(1)?,
                            author: r.get(2)?,
                            client_id: r.get(3)?,
                            body: r.get(4)?,
                            created_at: r.get(5)?,
                        })
                    })
                    .map_err(state::sql(path))?;
                for row in msg_rows {
                    website_messages.push(row.map_err(state::sql(path))?);
                }
            }
        }

        let mut email_responder_messages = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT company, responder_key, mailbox, provider_message_id, thread_id,
                            sender_email, received_at, status, draft_id, sent_at,
                            author_conversation_id, reviewer_conversation_id, review_rounds,
                            unresolved_findings_json, created_at, updated_at
                     FROM email_responder_messages
                     WHERE company = ?1 AND lower(sender_email) = ?2
                     ORDER BY updated_at DESC",
                )
                .map_err(state::sql(path))?;
            let mut rows = stmt
                .query(params![company.as_str(), normalized_email])
                .map_err(state::sql(path))?;
            while let Some(row) = rows.next().map_err(state::sql(path))? {
                email_responder_messages.push(row_to_email_message(path, row)?);
            }
        }

        Ok(HelpdeskExport {
            company: company.clone(),
            email: normalized_email.to_owned(),
            conversations,
            turns,
            steps,
            channels,
            daily_usage,
            website_conversations,
            website_messages,
            email_responder_messages,
        })
    })?;

    Ok(result.unwrap_or_else(|| HelpdeskExport {
        company: company.clone(),
        email: normalized_email.to_owned(),
        conversations: Vec::new(),
        turns: Vec::new(),
        steps: Vec::new(),
        channels: Vec::new(),
        daily_usage: Vec::new(),
        website_conversations: Vec::new(),
        website_messages: Vec::new(),
        email_responder_messages: Vec::new(),
    }))
}

/// Shared atomic cleanup executed after matched `helpdesk_channels` rows are
/// deleted in `erase_for_email` or `erase_for_channel`:
/// 1. For each `(connector, conversation, sender_id)` matching a 1:1 website
///    visitor (`sender_id == visitor:<conversation>`), deletes the scoped
///    `website_chat_messages` and `website_chat_conversations` row for
///    `(company, connector, conversation)`.
/// 2. For each distinct `(connector, conversation)` that has no remaining
///    `helpdesk_channels` rows for another sender in `company`, deletes its
///    `helpdesk_processed_messages` deduplication markers.
fn erase_channel_website_and_markers(
    tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
    company: &ProjectSlug,
    channel_keys: &[(String, String, String)],
) -> Result<(usize, usize, usize), StateError> {
    let path = state::db_path(tx);
    let mut website_conversations_deleted = 0usize;
    let mut website_messages_deleted = 0usize;
    let mut processed_messages_deleted = 0usize;
    let mut visited_conversations = BTreeSet::new();

    for (conn_key, conv_key, sender_key) in channel_keys {
        if *sender_key == format!("visitor:{conv_key}") {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM website_chat_conversations
                     WHERE id = ?1 AND company = ?2 AND connector = ?3",
                    params![conv_key, company.as_str(), conn_key],
                    |r| r.get(0),
                )
                .optional()
                .map_err(state::sql(&path))?;
            if exists.is_some() {
                website_messages_deleted += tx
                    .execute(
                        "DELETE FROM website_chat_messages WHERE conversation = ?1",
                        params![conv_key],
                    )
                    .map_err(state::sql(&path))?;
                website_conversations_deleted += tx
                    .execute(
                        "DELETE FROM website_chat_conversations
                         WHERE id = ?1 AND company = ?2 AND connector = ?3",
                        params![conv_key, company.as_str(), conn_key],
                    )
                    .map_err(state::sql(&path))?;
            }
        }
        visited_conversations.insert((conn_key.as_str(), conv_key.as_str()));
    }

    for (conn_key, conv_key) in visited_conversations {
        let other_sender_remains: bool = tx
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM helpdesk_channels
                     WHERE company = ?1 AND connector = ?2 AND conversation = ?3
                 )",
                params![company.as_str(), conn_key, conv_key],
                |r| r.get(0),
            )
            .map_err(state::sql(&path))?;
        if !other_sender_remains {
            processed_messages_deleted += tx
                .execute(
                    "DELETE FROM helpdesk_processed_messages
                     WHERE company = ?1 AND connector = ?2 AND conversation = ?3",
                    params![company.as_str(), conn_key, conv_key],
                )
                .map_err(state::sql(&path))?;
        }
    }

    Ok((
        website_conversations_deleted,
        website_messages_deleted,
        processed_messages_deleted,
    ))
}

/// Atomically erases every conversation (cascading to all its turns and steps,
/// including pre-verification turns), channel links, verification tokens,
/// email throttles, and daily usage rows for `(company, lower(verified_email))`
/// from `state/helpdesk.db`, then reclaims freelist and WAL pages via
/// `VACUUM` + `PRAGMA wal_checkpoint(TRUNCATE)`.
pub(crate) fn erase_for_email(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    normalized_email: &str,
) -> Result<HelpdeskEraseReport, StateError> {
    if !helpdesk_exists(helpdesk)? {
        return Ok(HelpdeskEraseReport {
            company: company.clone(),
            email: normalized_email.to_owned(),
            conversations_deleted: 0,
            turns_deleted: 0,
            steps_deleted: 0,
            channels_deleted: 0,
            tokens_deleted: 0,
            daily_usage_deleted: 0,
            website_conversations_deleted: 0,
            website_messages_deleted: 0,
            processed_messages_deleted: 0,
            email_responder_messages_deleted: 0,
            erased_conversation_ids: Vec::new(),
            vacuumed: false,
        });
    }

    struct EmailEraseCounts {
        conversations_deleted: usize,
        turns_deleted: usize,
        steps_deleted: usize,
        channels_deleted: usize,
        tokens_deleted: usize,
        daily_usage_deleted: usize,
        website_conversations_deleted: usize,
        website_messages_deleted: usize,
        processed_messages_deleted: usize,
        email_responder_messages_deleted: usize,
        erased_conversation_ids: Vec<String>,
    }

    let (counts, vacuumed) = helpdesk.write_and_reclaim(|tx| {
        let path = state::db_path(tx);
        let mut conv_ids = BTreeSet::new();

        for sql in [
            "SELECT id FROM helpdesk_conversations
             WHERE company = ?1 AND lower(verified_email) = ?2",
            "SELECT DISTINCT t.conversation_id
             FROM helpdesk_turns t
             JOIN helpdesk_conversations c ON c.id = t.conversation_id
             WHERE c.company = ?1 AND lower(t.verified_email) = ?2",
            "SELECT DISTINCT conversation_id
             FROM helpdesk_steps
             WHERE company = ?1 AND lower(verified_email) = ?2",
            "SELECT DISTINCT jailed_conversation_id
             FROM helpdesk_channels
             WHERE company = ?1 AND lower(verified_email) = ?2
               AND jailed_conversation_id IS NOT NULL",
            "SELECT DISTINCT author_conversation_id
             FROM email_responder_messages
             WHERE company = ?1 AND lower(sender_email) = ?2
               AND author_conversation_id IS NOT NULL",
            "SELECT DISTINCT reviewer_conversation_id
             FROM email_responder_messages
             WHERE company = ?1 AND lower(sender_email) = ?2
               AND reviewer_conversation_id IS NOT NULL",
        ] {
            let mut stmt = tx.prepare(sql).map_err(state::sql(&path))?;
            let rows = stmt
                .query_map(params![company.as_str(), normalized_email], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(state::sql(&path))?;
            for id in rows {
                conv_ids.insert(id.map_err(state::sql(&path))?);
            }
        }

        // Collect matching `(connector, conversation, sender_id)` keys so
        // verification tokens for those exact channels are wiped without
        // touching other senders in a shared room.
        let channel_keys: Vec<(String, String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT connector, conversation, sender_id FROM helpdesk_channels
                     WHERE company = ?1 AND lower(verified_email) = ?2",
                )
                .map_err(state::sql(&path))?;
            let rows = stmt
                .query_map(params![company.as_str(), normalized_email], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(state::sql(&path))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(&path))?
        };

        let mut turns_deleted = 0usize;
        let mut steps_deleted = 0usize;
        let mut conversations_deleted = 0usize;

        for cid in &conv_ids {
            let s_count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM helpdesk_steps WHERE conversation_id = ?1",
                    params![cid],
                    |r| r.get(0),
                )
                .map_err(state::sql(&path))?;
            let t_count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM helpdesk_turns WHERE conversation_id = ?1",
                    params![cid],
                    |r| r.get(0),
                )
                .map_err(state::sql(&path))?;
            let c_deleted = tx
                .execute(
                    "DELETE FROM helpdesk_conversations WHERE id = ?1",
                    params![cid],
                )
                .map_err(state::sql(&path))?;
            conversations_deleted += c_deleted;
            turns_deleted += usize::try_from(t_count).unwrap_or(0);
            steps_deleted += usize::try_from(s_count).unwrap_or(0);
        }

        let channels_deleted = tx
            .execute(
                "DELETE FROM helpdesk_channels
                 WHERE company = ?1 AND lower(verified_email) = ?2",
                params![company.as_str(), normalized_email],
            )
            .map_err(state::sql(&path))?;

        let mut tokens_deleted = tx
            .execute(
                "DELETE FROM helpdesk_verification_tokens
                 WHERE company = ?1 AND lower(email) = ?2",
                params![company.as_str(), normalized_email],
            )
            .map_err(state::sql(&path))?;

        for (conn_key, conv_key, sender_key) in &channel_keys {
            tokens_deleted += tx
                .execute(
                    "DELETE FROM helpdesk_verification_tokens
                     WHERE company = ?1 AND connector = ?2 AND conversation = ?3 AND sender_id = ?4",
                    params![company.as_str(), conn_key, conv_key, sender_key],
                )
                .map_err(state::sql(&path))?;
        }

        let throttles_deleted = tx
            .execute(
                "DELETE FROM helpdesk_email_throttles
                 WHERE company = ?1 AND lower(email) = ?2",
                params![company.as_str(), normalized_email],
            )
            .map_err(state::sql(&path))?;

        let daily_usage_deleted = tx
            .execute(
                "DELETE FROM helpdesk_daily_usage
                 WHERE company = ?1 AND lower(verified_email) = ?2",
                params![company.as_str(), normalized_email],
            )
            .map_err(state::sql(&path))?;

        let (
            website_conversations_deleted,
            website_messages_deleted,
            processed_messages_deleted,
        ) = erase_channel_website_and_markers(tx, company, &channel_keys)?;

        let email_responder_messages_deleted = tx
            .execute(
                "DELETE FROM email_responder_messages
                 WHERE company = ?1 AND lower(sender_email) = ?2",
                params![company.as_str(), normalized_email],
            )
            .map_err(state::sql(&path))?;

        let deleted_any = conversations_deleted > 0
            || turns_deleted > 0
            || steps_deleted > 0
            || channels_deleted > 0
            || tokens_deleted > 0
            || throttles_deleted > 0
            || daily_usage_deleted > 0
            || website_conversations_deleted > 0
            || website_messages_deleted > 0
            || processed_messages_deleted > 0
            || email_responder_messages_deleted > 0;
        let ids: Vec<String> = conv_ids.into_iter().collect();
        Ok((
            EmailEraseCounts {
                conversations_deleted,
                turns_deleted,
                steps_deleted,
                channels_deleted,
                tokens_deleted,
                daily_usage_deleted,
                website_conversations_deleted,
                website_messages_deleted,
                processed_messages_deleted,
                email_responder_messages_deleted,
                erased_conversation_ids: ids,
            },
            deleted_any,
        ))
    })?;

    Ok(HelpdeskEraseReport {
        company: company.clone(),
        email: normalized_email.to_owned(),
        conversations_deleted: counts.conversations_deleted,
        turns_deleted: counts.turns_deleted,
        steps_deleted: counts.steps_deleted,
        channels_deleted: counts.channels_deleted,
        tokens_deleted: counts.tokens_deleted,
        daily_usage_deleted: counts.daily_usage_deleted,
        website_conversations_deleted: counts.website_conversations_deleted,
        website_messages_deleted: counts.website_messages_deleted,
        processed_messages_deleted: counts.processed_messages_deleted,
        email_responder_messages_deleted: counts.email_responder_messages_deleted,
        erased_conversation_ids: counts.erased_conversation_ids,
        vacuumed,
    })
}

/// Atomically erases one visitor channel record (including never-verified
/// human-only conversations that have no email address), its pending tokens,
/// website chat session/transcript, processed-message markers, and any linked
/// jailed conversation/turns/steps, then runs `VACUUM` +
/// `PRAGMA wal_checkpoint(TRUNCATE)`.
pub(crate) fn erase_for_channel(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    channel_ref: &str,
) -> Result<HelpdeskEraseReport, StateError> {
    if !helpdesk_exists(helpdesk)? {
        return Ok(HelpdeskEraseReport {
            company: company.clone(),
            email: String::new(),
            conversations_deleted: 0,
            turns_deleted: 0,
            steps_deleted: 0,
            channels_deleted: 0,
            tokens_deleted: 0,
            daily_usage_deleted: 0,
            website_conversations_deleted: 0,
            website_messages_deleted: 0,
            processed_messages_deleted: 0,
            email_responder_messages_deleted: 0,
            erased_conversation_ids: Vec::new(),
            vacuumed: false,
        });
    }

    struct ChannelEraseCounts {
        conversations_deleted: usize,
        turns_deleted: usize,
        steps_deleted: usize,
        channels_deleted: usize,
        tokens_deleted: usize,
        website_conversations_deleted: usize,
        website_messages_deleted: usize,
        processed_messages_deleted: usize,
        erased_conversation_ids: Vec<String>,
    }

    let (counts, vacuumed) = helpdesk.write_and_reclaim(|tx| {
        let path = state::db_path(tx);
        struct ChannelEraseRow {
            conn_key: String,
            conv_key: String,
            sender_key: String,
            jailed_id: Option<String>,
        }
        let found = tx
            .query_row(
                "SELECT connector, conversation, sender_id, jailed_conversation_id
                 FROM helpdesk_channels
                 WHERE company = ?1 AND channel_ref = ?2",
                params![company.as_str(), channel_ref],
                |r| {
                    Ok(ChannelEraseRow {
                        conn_key: r.get(0)?,
                        conv_key: r.get(1)?,
                        sender_key: r.get(2)?,
                        jailed_id: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(state::sql(&path))?;

        let Some(ChannelEraseRow {
            conn_key,
            conv_key,
            sender_key,
            jailed_id,
        }) = found
        else {
            return Ok((
                ChannelEraseCounts {
                    conversations_deleted: 0,
                    turns_deleted: 0,
                    steps_deleted: 0,
                    channels_deleted: 0,
                    tokens_deleted: 0,
                    website_conversations_deleted: 0,
                    website_messages_deleted: 0,
                    processed_messages_deleted: 0,
                    erased_conversation_ids: Vec::new(),
                },
                false,
            ));
        };

        let mut conversations_deleted = 0usize;
        let mut turns_deleted = 0usize;
        let mut steps_deleted = 0usize;
        let mut erased_ids = Vec::new();
        if let Some(cid) = jailed_id {
            let s_count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM helpdesk_steps WHERE conversation_id = ?1",
                    params![cid],
                    |r| r.get(0),
                )
                .map_err(state::sql(&path))?;
            let t_count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM helpdesk_turns WHERE conversation_id = ?1",
                    params![cid],
                    |r| r.get(0),
                )
                .map_err(state::sql(&path))?;
            conversations_deleted += tx
                .execute(
                    "DELETE FROM helpdesk_conversations WHERE id = ?1",
                    params![cid],
                )
                .map_err(state::sql(&path))?;
            turns_deleted += usize::try_from(t_count).unwrap_or(0);
            steps_deleted += usize::try_from(s_count).unwrap_or(0);
            erased_ids.push(cid);
        }

        let channels_deleted = tx
            .execute(
                "DELETE FROM helpdesk_channels WHERE company = ?1 AND channel_ref = ?2",
                params![company.as_str(), channel_ref],
            )
            .map_err(state::sql(&path))?;
        let tokens_deleted = tx
            .execute(
                "DELETE FROM helpdesk_verification_tokens
                 WHERE company = ?1 AND connector = ?2 AND conversation = ?3 AND sender_id = ?4",
                params![company.as_str(), conn_key, conv_key, sender_key],
            )
            .map_err(state::sql(&path))?;

        let channel_keys = [(conn_key, conv_key, sender_key)];
        let (website_conversations_deleted, website_messages_deleted, processed_messages_deleted) =
            erase_channel_website_and_markers(tx, company, &channel_keys)?;

        let deleted_any = conversations_deleted > 0
            || channels_deleted > 0
            || tokens_deleted > 0
            || website_conversations_deleted > 0
            || website_messages_deleted > 0
            || processed_messages_deleted > 0;
        Ok((
            ChannelEraseCounts {
                conversations_deleted,
                turns_deleted,
                steps_deleted,
                channels_deleted,
                tokens_deleted,
                website_conversations_deleted,
                website_messages_deleted,
                processed_messages_deleted,
                erased_conversation_ids: erased_ids,
            },
            deleted_any,
        ))
    })?;

    Ok(HelpdeskEraseReport {
        company: company.clone(),
        email: String::new(),
        conversations_deleted: counts.conversations_deleted,
        turns_deleted: counts.turns_deleted,
        steps_deleted: counts.steps_deleted,
        channels_deleted: counts.channels_deleted,
        tokens_deleted: counts.tokens_deleted,
        daily_usage_deleted: 0,
        website_conversations_deleted: counts.website_conversations_deleted,
        website_messages_deleted: counts.website_messages_deleted,
        processed_messages_deleted: counts.processed_messages_deleted,
        email_responder_messages_deleted: 0,
        erased_conversation_ids: counts.erased_conversation_ids,
        vacuumed,
    })
}

/// Applies tiered automatic retention pruning over `state/helpdesk.db` using
/// per-company `HelpdeskRetentionConfig` windows (falling back to shipped
/// defaults for unconfigured or removed companies), fails stale crashed
/// `running` turns, and reclaims freelist + WAL pages whenever rows were
/// deleted or a previous reclaim marker is pending.
pub(crate) fn prune_expired(
    helpdesk: &HelpdeskStore,
    company_retentions: &BTreeMap<ProjectSlug, HelpdeskRetentionConfig>,
    now: Timestamp,
) -> Result<HelpdeskRetentionReport, StateError> {
    if !helpdesk_exists(helpdesk)? {
        return Ok(HelpdeskRetentionReport::default());
    }
    let defaults = HelpdeskRetentionConfig::default();
    let stale_running_cutoff = now
        .checked_sub(STALE_RUNNING_TURN_AGE)
        .unwrap_or(Timestamp::MIN)
        .to_string();
    let token_consumed_cutoff = now
        .checked_sub(TOKEN_AND_THROTTLE_RETENTION)
        .unwrap_or(Timestamp::MIN)
        .to_string();
    let processed_cutoff = now
        .checked_sub(PROCESSED_MESSAGE_RETENTION)
        .unwrap_or(Timestamp::MIN)
        .to_string();
    let daily_usage_cutoff_day = utc_day_string(
        now.checked_sub(DAILY_USAGE_RETENTION)
            .unwrap_or(Timestamp::MIN),
    );
    let now_str = now.to_string();

    let (
        (steps_pruned, conversations_pruned, channels_pruned, tokens_pruned, stale_turns_failed),
        vacuumed,
    ) = helpdesk.write_and_reclaim(|tx| {
        let path = state::db_path(tx);

        // 1. Mark crashed turns stuck in `running` past the deadline+grace
        //    window as failed so their `request_id` does not stay wedged.
        let stale_turns_failed = tx
            .execute(
                "UPDATE helpdesk_turns
                 SET status = 'failed',
                     error_summary = 'jailed turn interrupted before completion',
                     completed_at = ?2
                 WHERE status = 'running'
                   AND julianday(created_at) < julianday(?1)",
                params![stale_running_cutoff, now_str],
            )
            .map_err(state::sql(&path))?;

        // 2. Prune global short-lived operational rows across all companies.
        let tokens_pruned = tx
            .execute(
                "DELETE FROM helpdesk_verification_tokens
                 WHERE julianday(expires_at) <= julianday(?1)
                    OR (consumed_at IS NOT NULL AND julianday(consumed_at) < julianday(?2))",
                params![now_str, token_consumed_cutoff],
            )
            .map_err(state::sql(&path))?;

        let throttles_pruned = tx
            .execute(
                "DELETE FROM helpdesk_email_throttles
                 WHERE julianday(last_sent_at) < julianday(?1)",
                params![token_consumed_cutoff],
            )
            .map_err(state::sql(&path))?;

        let usage_pruned = tx
            .execute(
                "DELETE FROM helpdesk_daily_usage
                 WHERE utc_day < ?1",
                params![daily_usage_cutoff_day],
            )
            .map_err(state::sql(&path))?;

        let processed_pruned = tx
            .execute(
                "DELETE FROM helpdesk_processed_messages
                 WHERE julianday(created_at) < julianday(?1)",
                params![processed_cutoff],
            )
            .map_err(state::sql(&path))?;

        // 3. Discover every company present in any help-desk table.
        let mut companies = BTreeSet::new();
        for sql in [
            "SELECT DISTINCT company FROM helpdesk_conversations",
            "SELECT DISTINCT company FROM helpdesk_steps",
            "SELECT DISTINCT company FROM helpdesk_channels",
            "SELECT DISTINCT company FROM helpdesk_verification_tokens",
            "SELECT DISTINCT company FROM helpdesk_email_throttles",
            "SELECT DISTINCT company FROM helpdesk_daily_usage",
            "SELECT DISTINCT company FROM email_responder_messages",
        ] {
            let mut stmt = tx.prepare(sql).map_err(state::sql(&path))?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(state::sql(&path))?;
            for company in rows {
                companies.insert(company.map_err(state::sql(&path))?);
            }
        }

        let mut steps_pruned = 0usize;
        let mut conversations_pruned = 0usize;
        let mut channels_pruned = 0usize;
        let mut email_messages_pruned = 0usize;

        for company_raw in &companies {
            let retention = ProjectSlug::parse(company_raw)
                .ok()
                .and_then(|slug| company_retentions.get(&slug).copied())
                .unwrap_or(defaults);

            let steps_cutoff = now
                .checked_sub(retention.tool_steps)
                .unwrap_or(Timestamp::MIN)
                .to_string();
            let conv_cutoff = now
                .checked_sub(retention.conversations)
                .unwrap_or(Timestamp::MIN)
                .to_string();
            let verified_link_cutoff = now
                .checked_sub(retention.verified_links)
                .unwrap_or(Timestamp::MIN)
                .to_string();
            let unverified_channel_cutoff = now
                .checked_sub(
                    retention
                        .conversations
                        .min(UNVERIFIED_CHANNEL_MAX_RETENTION),
                )
                .unwrap_or(Timestamp::MIN)
                .to_string();

            steps_pruned += tx
                .execute(
                    "DELETE FROM helpdesk_steps
                     WHERE company = ?1
                       AND julianday(created_at) < julianday(?2)",
                    params![company_raw, steps_cutoff],
                )
                .map_err(state::sql(&path))?;

            conversations_pruned += tx
                .execute(
                    "DELETE FROM helpdesk_conversations
                     WHERE company = ?1
                       AND julianday(updated_at) < julianday(?2)",
                    params![company_raw, conv_cutoff],
                )
                .map_err(state::sql(&path))?;

            // Prune unverified email-less channels (e.g. human-only contacts)
            // after bounded short inactivity so channel-ID PII does not linger.
            channels_pruned += tx
                .execute(
                    "DELETE FROM helpdesk_channels
                     WHERE company = ?1
                       AND verified_email IS NULL
                       AND julianday(updated_at) < julianday(?2)",
                    params![company_raw, unverified_channel_cutoff],
                )
                .map_err(state::sql(&path))?;

            // Prune verified channel links independently on `retention.verified_links`.
            channels_pruned += tx
                .execute(
                    "DELETE FROM helpdesk_channels
                     WHERE company = ?1
                       AND verified_email IS NOT NULL
                       AND verified_at IS NOT NULL
                       AND julianday(verified_at) < julianday(?2)",
                    params![company_raw, verified_link_cutoff],
                )
                .map_err(state::sql(&path))?;

            email_messages_pruned += tx
                .execute(
                    "DELETE FROM email_responder_messages
                     WHERE company = ?1
                       AND julianday(updated_at) < julianday(?2)",
                    params![company_raw, conv_cutoff],
                )
                .map_err(state::sql(&path))?;
        }

        let deleted_any = steps_pruned > 0
            || conversations_pruned > 0
            || channels_pruned > 0
            || email_messages_pruned > 0
            || tokens_pruned > 0
            || throttles_pruned > 0
            || usage_pruned > 0
            || processed_pruned > 0;
        Ok((
            (
                steps_pruned,
                conversations_pruned,
                channels_pruned,
                tokens_pruned,
                stale_turns_failed,
            ),
            deleted_any,
        ))
    })?;

    Ok(HelpdeskRetentionReport {
        steps_pruned,
        conversations_pruned,
        channels_pruned,
        tokens_pruned,
        stale_turns_failed,
        vacuumed,
    })
}

fn helpdesk_exists(helpdesk: &HelpdeskStore) -> Result<bool, StateError> {
    // Runs the state-db v68 guard and checks store presence without creating it.
    Ok(helpdesk.read(|_, _| Ok(()))?.is_some())
}

/// Periodic runner maintenance entry point for `state/helpdesk.db` retention
/// pruning, freelist reclamation, and crash-orphan jail container reaping.
pub fn maintain_helpdesk(
    home: &Home,
    admitted: &Admitted,
    now: Timestamp,
) -> HelpdeskRetentionReport {
    let mut retentions = BTreeMap::new();
    let mut any_jailed_company = false;
    for company in admitted.companies() {
        retentions.insert(company.name.clone(), company.helpdesk.retention);
        if company.jailed_runtime.is_some() {
            any_jailed_company = true;
        }
    }
    let has_helpdesk_db = home.helpdesk_db_file().exists();
    if any_jailed_company || has_helpdesk_db {
        let _ = reap_orphaned_containers(home, now);
    }
    if !has_helpdesk_db {
        return HelpdeskRetentionReport::default();
    }
    let helpdesk = HelpdeskStore::new(home);
    match prune_expired(&helpdesk, &retentions, now) {
        Ok(report) => {
            if report.steps_pruned > 0
                || report.conversations_pruned > 0
                || report.channels_pruned > 0
                || report.tokens_pruned > 0
                || report.stale_turns_failed > 0
            {
                tracing::info!(
                    event = "helpdesk_retention_pruned",
                    steps_pruned = report.steps_pruned,
                    conversations_pruned = report.conversations_pruned,
                    channels_pruned = report.channels_pruned,
                    tokens_pruned = report.tokens_pruned,
                    stale_turns_failed = report.stale_turns_failed,
                    vacuumed = report.vacuumed,
                    "pruned expired help-desk records from state/helpdesk.db"
                );
            } else {
                let _ = helpdesk.finish_reclaim_if_exists();
            }
            report
        }
        Err(error) => {
            tracing::warn!(
                event = "helpdesk_retention_failed",
                error = %error,
                "periodic help-desk retention maintenance failed"
            );
            HelpdeskRetentionReport::default()
        }
    }
}

/// Lightweight startup reaper invoked when `instrukt run` starts on a guest
/// hosting jailed procedures or holding `state/helpdesk.db`.
pub fn reap_on_startup(home: &Home, admitted: &Admitted, now: Timestamp) -> ReapReport {
    let any_jailed = admitted
        .companies()
        .iter()
        .any(|c| c.jailed_runtime.is_some());
    if !any_jailed && !home.helpdesk_db_file().exists() {
        return ReapReport::default();
    }
    reap_orphaned_containers(home, now)
}

/// Builds chronological `(user, assistant)` replay entries from `recent_desc`
/// (newest completed turns first), enforcing both `max_turns` and `max_bytes`
/// UTF-8 safety caps without LLM compaction. Always keeps complete pairs from
/// the newest suffix; if even the newest completed pair exceeds `max_bytes`,
/// returns an empty history so the current turn input still runs cleanly.
pub fn build_bounded_history_entries(
    recent_desc: &[JailedTurnRecord],
    max_turns: usize,
    max_bytes: usize,
) -> Vec<HistoryEntry> {
    let mut kept_newest_first: Vec<&JailedTurnRecord> = Vec::new();
    let mut total_bytes = 0usize;
    for turn in recent_desc {
        if turn.status != "completed" {
            continue;
        }
        if kept_newest_first.len() >= max_turns {
            break;
        }
        let pair_bytes = turn.input_text.len() + turn.reply_text.as_deref().map_or(0, str::len);
        if total_bytes.saturating_add(pair_bytes) > max_bytes {
            break;
        }
        total_bytes += pair_bytes;
        kept_newest_first.push(turn);
    }

    let mut out = Vec::with_capacity(kept_newest_first.len() * 2);
    for turn in kept_newest_first.into_iter().rev() {
        let ts = turn
            .created_at
            .parse::<Timestamp>()
            .map(|t| t.as_millisecond())
            .unwrap_or(0);
        out.push(HistoryEntry {
            role: "user".into(),
            content: turn.input_text.clone(),
            timestamp: ts,
        });
        if let Some(reply) = turn.reply_text.as_ref() {
            let reply_ts = turn
                .completed_at
                .as_deref()
                .and_then(|s| s.parse::<Timestamp>().ok())
                .map(|t| t.as_millisecond())
                .unwrap_or(ts);
            out.push(HistoryEntry {
                role: "assistant".into(),
                content: reply.clone(),
                timestamp: reply_ts,
            });
        }
    }
    out
}
