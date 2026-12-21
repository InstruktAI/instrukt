//! GDPR export/erasure, tiered automatic retention pruning, bounded history
//! replay, and startup/periodic maintenance for `state/helpdesk.db`
//! (`project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::config::{Admitted, HelpdeskRetentionConfig};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::_container::{HistoryEntry, ReapReport, reap_orphaned_containers};
use super::_helpdesk_db::HelpdeskStore;
use super::_store::{
    JailedConversationRecord, JailedStepRecord, JailedTurnRecord, parse_conversation, parse_step,
    row_to_raw_conversation, row_to_raw_step, row_to_turn,
};
use crate::state::{self, StateError};

/// Maximum age a `running` help-desk turn may remain without completion before
/// periodic maintenance marks it failed so crashed turns do not wedge retries.
const STALE_RUNNING_TURN_AGE: SignedDuration = SignedDuration::from_secs(20 * 60);

/// GDPR right-of-access export payload for one `(company, email)` across
/// `state/helpdesk.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpdeskExport {
    pub company: ProjectSlug,
    pub email: String,
    pub conversations: Vec<JailedConversationRecord>,
    pub turns: Vec<JailedTurnRecord>,
    pub steps: Vec<JailedStepRecord>,
}

/// Outcome of an atomic GDPR right-to-erasure deletion in `state/helpdesk.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpdeskEraseReport {
    pub company: ProjectSlug,
    pub email: String,
    pub conversations_deleted: usize,
    pub turns_deleted: usize,
    pub steps_deleted: usize,
    pub erased_conversation_ids: Vec<String>,
    pub vacuumed: bool,
}

/// Outcome of one periodic retention maintenance sweep over `state/helpdesk.db`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpdeskRetentionReport {
    pub steps_pruned: usize,
    pub conversations_pruned: usize,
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

/// Reads all conversations, turns, and audited tool steps matching
/// `(company, lower(verified_email))` from one read-only snapshot of
/// `state/helpdesk.db`.
pub(crate) fn export_for_email(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    normalized_email: &str,
) -> Result<HelpdeskExport, StateError> {
    let result = helpdesk.read(|conn, path| {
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

        Ok(HelpdeskExport {
            company: company.clone(),
            email: normalized_email.to_owned(),
            conversations,
            turns,
            steps,
        })
    })?;

    Ok(result.unwrap_or_else(|| HelpdeskExport {
        company: company.clone(),
        email: normalized_email.to_owned(),
        conversations: Vec::new(),
        turns: Vec::new(),
        steps: Vec::new(),
    }))
}

/// Atomically erases every conversation (cascading to all its turns and steps,
/// including pre-verification turns) and associated records for
/// `(company, lower(verified_email))` from `state/helpdesk.db`, then reclaims
/// freelist and WAL pages via `VACUUM` + `PRAGMA wal_checkpoint(TRUNCATE)`.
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
            erased_conversation_ids: Vec::new(),
            vacuumed: false,
        });
    }

    let ((conversations_deleted, turns_deleted, steps_deleted, erased_conversation_ids), vacuumed) =
        helpdesk.write_and_reclaim(|tx| {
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
                // Also erase any matching website-chat transcript in the same
                // atomic `state/helpdesk.db` transaction (`ON DELETE CASCADE`
                // removes `website_chat_messages`; `write_and_reclaim` vacuums
                // and truncates WAL).
                tx.execute(
                    "DELETE FROM website_chat_conversations WHERE id = ?1 AND company = ?2",
                    params![cid, company.as_str()],
                )
                .map_err(state::sql(&path))?;
                conversations_deleted += c_deleted;
                turns_deleted += usize::try_from(t_count).unwrap_or(0);
                steps_deleted += usize::try_from(s_count).unwrap_or(0);
            }

            let deleted_any = conversations_deleted > 0 || turns_deleted > 0 || steps_deleted > 0;
            let ids: Vec<String> = conv_ids.into_iter().collect();
            Ok((
                (conversations_deleted, turns_deleted, steps_deleted, ids),
                deleted_any,
            ))
        })?;

    Ok(HelpdeskEraseReport {
        company: company.clone(),
        email: normalized_email.to_owned(),
        conversations_deleted,
        turns_deleted,
        steps_deleted,
        erased_conversation_ids,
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
    let now_str = now.to_string();

    let ((steps_pruned, conversations_pruned, stale_turns_failed), vacuumed) = helpdesk
        .write_and_reclaim(|tx| {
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

            // 2. Discover every company present in conversations or steps.
            let mut companies = BTreeSet::new();
            for sql in [
                "SELECT DISTINCT company FROM helpdesk_conversations",
                "SELECT DISTINCT company FROM helpdesk_steps",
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
            }

            let deleted_any = steps_pruned > 0 || conversations_pruned > 0;
            Ok((
                (steps_pruned, conversations_pruned, stale_turns_failed),
                deleted_any,
            ))
        })?;

    Ok(HelpdeskRetentionReport {
        steps_pruned,
        conversations_pruned,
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
                || report.stale_turns_failed > 0
            {
                tracing::info!(
                    event = "helpdesk_retention_pruned",
                    steps_pruned = report.steps_pruned,
                    conversations_pruned = report.conversations_pruned,
                    stale_turns_failed = report.stale_turns_failed,
                    vacuumed = report.vacuumed,
                    "pruned expired help-desk records from state/helpdesk.db"
                );
            } else {
                // Finish any previously interrupted reclaim marker even when no
                // new rows expired on this pass.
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
