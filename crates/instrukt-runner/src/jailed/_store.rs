//! Durable SQLite persistence for stranger-facing help-desk conversations,
//! turns, and audited tool steps inside `state/helpdesk.db` (ADR-0013), plus
//! deduplicated provider failure episodes in `state/instrukt.db` so episode
//! opening stays atomic with `OperatorAttentionRequested` in `events`.

use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::_helpdesk_db::HelpdeskStore;
use crate::events::{EmissionContext, EventHomeOwner, OperatorAttentionRequested};
use crate::standing::BindingHome;
use crate::state::{self, RunnerState, StateError};
use crate::transport::EventScope;

/// Whether a jailed conversation belongs to an unauthenticated visitor or an
/// authenticated customer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrincipalKind {
    Visitor,
    Customer,
}

impl PrincipalKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Visitor => "visitor",
            Self::Customer => "customer",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "visitor" => Some(Self::Visitor),
            "customer" => Some(Self::Customer),
            _ => None,
        }
    }
}

/// Kind of jailed provider failure episode tracked for deduplicated operator
/// anomaly alerting (`runner.notify` / `instrukt events status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureEpisodeKind {
    AuthFailure,
    CandidatesExhausted,
}

impl FailureEpisodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AuthFailure => "auth_failure",
            Self::CandidatesExhausted => "candidates_exhausted",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "auth_failure" => Some(Self::AuthFailure),
            "candidates_exhausted" => Some(Self::CandidatesExhausted),
            _ => None,
        }
    }
}

/// Stored conversation metadata row from `helpdesk_conversations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JailedConversationRecord {
    pub id: String,
    pub company: ProjectSlug,
    pub procedure_id: SnippetId,
    pub principal_kind: PrincipalKind,
    pub principal_id: String,
    pub verified_email: Option<String>,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Stored turn row from `helpdesk_turns`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JailedTurnRecord {
    pub id: String,
    pub conversation_id: String,
    pub ordinal: i64,
    pub request_id: String,
    pub verified_email: Option<String>,
    pub input_text: String,
    pub reply_text: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub status: String,
    pub error_summary: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
}

/// Stored step & call audit row from `helpdesk_steps`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JailedStepRecord {
    pub id: i64,
    pub conversation_id: String,
    pub turn_id: String,
    pub attempt: i64,
    pub ordinal: i64,
    pub company: ProjectSlug,
    pub procedure_id: SnippetId,
    pub verified_email: Option<String>,
    pub provider: String,
    pub model: String,
    pub tool_kind: String,
    pub tool_target: String,
    pub arguments_json: String,
    pub decision: String,
    pub outcome: String,
    pub result_text: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
}

/// Open or closed jailed provider failure episode from `jailed_failure_episodes`
/// in `state/instrukt.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureEpisode {
    pub company: ProjectSlug,
    pub slot_key: String,
    pub kind: FailureEpisodeKind,
    pub generation: i64,
    pub state: String,
    pub provider: Option<String>,
    pub summary: String,
    pub opened_at: String,
    pub closed_at: Option<String>,
    pub updated_at: String,
}

/// Input required to open a new pre-execution audit step in `helpdesk_steps`.
pub struct NewStepAudit<'a> {
    pub conversation_id: &'a str,
    pub turn_id: &'a str,
    pub attempt: i64,
    pub ordinal: i64,
    pub company: &'a ProjectSlug,
    pub procedure_id: &'a SnippetId,
    pub verified_email: Option<&'a str>,
    pub provider: &'a str,
    pub model: &'a str,
    pub tool_kind: &'a str,
    pub tool_target: &'a str,
    pub arguments_json: &'a str,
    pub decision: &'a str,
    pub outcome: &'a str,
    pub result_text: Option<&'a str>,
    pub now: Timestamp,
}

pub(crate) struct NewConversation<'a> {
    pub id: &'a str,
    pub company: &'a ProjectSlug,
    pub procedure_id: &'a SnippetId,
    pub principal_kind: PrincipalKind,
    pub principal_id: &'a str,
    pub verified_email: Option<&'a str>,
    pub now: Timestamp,
}

pub(crate) fn insert_conversation(
    helpdesk: &HelpdeskStore,
    conv: &NewConversation<'_>,
) -> Result<(), StateError> {
    let ts = conv.now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO helpdesk_conversations
                 (id, company, procedure_id, principal_kind, principal_id, verified_email, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, ?7)",
            params![
                conv.id,
                conv.company.as_str(),
                conv.procedure_id.as_str(),
                conv.principal_kind.as_str(),
                conv.principal_id,
                conv.verified_email,
                ts,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

pub(crate) fn load_conversation(
    helpdesk: &HelpdeskStore,
    id: &str,
) -> Result<Option<JailedConversationRecord>, StateError> {
    helpdesk
        .read(|conn, path| {
            let row = conn
                .query_row(
                    "SELECT id, company, procedure_id, principal_kind, principal_id,
                            verified_email, status, created_at, updated_at
                     FROM helpdesk_conversations
                     WHERE id = ?1",
                    params![id],
                    row_to_raw_conversation,
                )
                .optional()
                .map_err(state::sql(path))?;
            row.map(|r| parse_conversation(path, r)).transpose()
        })
        .map(|opt| opt.flatten())
}

pub(crate) fn find_turn_by_request(
    helpdesk: &HelpdeskStore,
    conversation_id: &str,
    request_id: &str,
) -> Result<Option<JailedTurnRecord>, StateError> {
    helpdesk
        .read(|conn, path| {
            conn.query_row(
                "SELECT id, conversation_id, ordinal, request_id, verified_email,
                        input_text, reply_text, provider, model, status, error_summary,
                        created_at, completed_at
                 FROM helpdesk_turns
                 WHERE conversation_id = ?1 AND request_id = ?2",
                params![conversation_id, request_id],
                row_to_turn,
            )
            .optional()
            .map_err(state::sql(path))
        })
        .map(|opt| opt.flatten())
}

pub(crate) fn is_turn_running(helpdesk: &HelpdeskStore, turn_id: &str) -> Result<bool, StateError> {
    Ok(helpdesk
        .read(|conn, path| {
            let running: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM helpdesk_turns WHERE id = ?1 AND status = 'running')",
                    params![turn_id],
                    |r| r.get(0),
                )
                .map_err(state::sql(path))?;
            Ok(running)
        })?
        .unwrap_or(false))
}

pub(crate) fn create_turn(
    helpdesk: &HelpdeskStore,
    turn_id: &str,
    conversation_id: &str,
    request_id: &str,
    verified_email: Option<&str>,
    input_text: &str,
    now: Timestamp,
) -> Result<i64, StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let ordinal: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(ordinal), 0) + 1 FROM helpdesk_turns WHERE conversation_id = ?1",
                params![conversation_id],
                |r| r.get(0),
            )
            .map_err(state::sql(&path))?;
        tx.execute(
            "INSERT INTO helpdesk_turns
                 (id, conversation_id, ordinal, request_id, verified_email, input_text, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'running', ?7)",
            params![
                turn_id,
                conversation_id,
                ordinal,
                request_id,
                verified_email,
                input_text,
                ts,
            ],
        )
        .map_err(state::sql(&path))?;
        tx.execute(
            "UPDATE helpdesk_conversations SET updated_at = ?2 WHERE id = ?1",
            params![conversation_id, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(ordinal)
    })
}

pub(crate) fn reopen_failed_turn(
    helpdesk: &HelpdeskStore,
    turn_id: &str,
    conversation_id: &str,
    now: Timestamp,
) -> Result<Option<u32>, StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let updated = tx
            .execute(
                "UPDATE helpdesk_turns
                 SET status = 'running', error_summary = NULL, completed_at = NULL
                 WHERE id = ?1 AND status = 'failed'",
                params![turn_id],
            )
            .map_err(state::sql(&path))?;
        if updated != 1 {
            return Ok(None);
        }
        let max_attempt: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(attempt), 0) FROM helpdesk_steps WHERE turn_id = ?1",
                params![turn_id],
                |r| r.get(0),
            )
            .map_err(state::sql(&path))?;
        tx.execute(
            "UPDATE helpdesk_conversations SET updated_at = ?2 WHERE id = ?1",
            params![conversation_id, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(Some(u32::try_from(max_attempt).unwrap_or(0)))
    })
}

pub(crate) fn complete_turn(
    helpdesk: &HelpdeskStore,
    turn_id: &str,
    conversation_id: &str,
    reply_text: &str,
    provider: &str,
    model: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE helpdesk_turns
             SET status = 'completed', reply_text = ?2, provider = ?3, model = ?4,
                 error_summary = NULL, completed_at = ?5
             WHERE id = ?1",
            params![turn_id, reply_text, provider, model, ts],
        )
        .map_err(state::sql(&path))?;
        tx.execute(
            "UPDATE helpdesk_conversations SET updated_at = ?2 WHERE id = ?1",
            params![conversation_id, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

pub(crate) fn fail_turn(
    helpdesk: &HelpdeskStore,
    turn_id: &str,
    conversation_id: &str,
    error_summary: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE helpdesk_turns
             SET status = 'failed', error_summary = ?2, completed_at = ?3
             WHERE id = ?1",
            params![turn_id, error_summary, ts],
        )
        .map_err(state::sql(&path))?;
        tx.execute(
            "UPDATE helpdesk_conversations SET updated_at = ?2 WHERE id = ?1",
            params![conversation_id, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Inserts a step/audit row BEFORE executing a proxied command (or recording a refusal).
/// If this fails, the caller must refuse execution so no unlogged call ever runs.
pub(crate) fn insert_step_audit(
    helpdesk: &HelpdeskStore,
    step: &NewStepAudit<'_>,
) -> Result<i64, StateError> {
    let ts = step.now.to_string();
    let completed_at = (step.outcome != "pending").then_some(ts.as_str());
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO helpdesk_steps
                 (conversation_id, turn_id, attempt, ordinal, company, procedure_id,
                  verified_email, provider, model, tool_kind, tool_target, arguments_json,
                  decision, outcome, result_text, created_at, completed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                step.conversation_id,
                step.turn_id,
                step.attempt,
                step.ordinal,
                step.company.as_str(),
                step.procedure_id.as_str(),
                step.verified_email,
                step.provider,
                step.model,
                step.tool_kind,
                step.tool_target,
                step.arguments_json,
                step.decision,
                step.outcome,
                step.result_text,
                ts,
                completed_at,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(tx.last_insert_rowid())
    })
}

pub(crate) fn finish_step_audit(
    helpdesk: &HelpdeskStore,
    step_id: i64,
    outcome: &str,
    result_text: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE helpdesk_steps
             SET outcome = ?2, result_text = ?3, completed_at = ?4
             WHERE id = ?1",
            params![step_id, outcome, result_text, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

pub(crate) fn load_turns(
    helpdesk: &HelpdeskStore,
    conversation_id: &str,
) -> Result<Vec<JailedTurnRecord>, StateError> {
    Ok(helpdesk
        .read(|conn, path| {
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
                .query_map(params![conversation_id], row_to_turn)
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))?;
            Ok(rows)
        })?
        .unwrap_or_default())
}

/// Loads at most `limit` newest completed turns for `conversation_id`, ordered
/// newest-first (`ordinal DESC`) for bounded `(user, assistant)` replay.
pub(crate) fn load_recent_completed_turns(
    helpdesk: &HelpdeskStore,
    conversation_id: &str,
    limit: usize,
) -> Result<Vec<JailedTurnRecord>, StateError> {
    let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
    Ok(helpdesk
        .read(|conn, path| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, conversation_id, ordinal, request_id, verified_email,
                            input_text, reply_text, provider, model, status, error_summary,
                            created_at, completed_at
                     FROM helpdesk_turns
                     WHERE conversation_id = ?1 AND status = 'completed'
                     ORDER BY ordinal DESC
                     LIMIT ?2",
                )
                .map_err(state::sql(path))?;
            let rows = stmt
                .query_map(params![conversation_id, limit_i64], row_to_turn)
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))?;
            Ok(rows)
        })?
        .unwrap_or_default())
}

pub(crate) fn load_steps_for_conversation(
    helpdesk: &HelpdeskStore,
    conversation_id: &str,
) -> Result<Vec<JailedStepRecord>, StateError> {
    query_steps(
        helpdesk,
        "WHERE conversation_id = ?1 ORDER BY id ASC",
        params![conversation_id],
    )
}

pub(crate) fn load_steps_for_turn(
    helpdesk: &HelpdeskStore,
    turn_id: &str,
) -> Result<Vec<JailedStepRecord>, StateError> {
    query_steps(
        helpdesk,
        "WHERE turn_id = ?1 ORDER BY id ASC",
        params![turn_id],
    )
}

pub(crate) fn load_audit_log(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    procedure_id: Option<&SnippetId>,
) -> Result<Vec<JailedStepRecord>, StateError> {
    match procedure_id {
        Some(proc_id) => query_steps(
            helpdesk,
            "WHERE company = ?1 AND procedure_id = ?2 ORDER BY id ASC",
            params![company.as_str(), proc_id.as_str()],
        ),
        None => query_steps(
            helpdesk,
            "WHERE company = ?1 ORDER BY id ASC",
            params![company.as_str()],
        ),
    }
}

pub(super) type RawConversation = (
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

pub(super) fn row_to_raw_conversation(
    r: &instrukt_core::state_db::rusqlite::Row<'_>,
) -> instrukt_core::state_db::rusqlite::Result<RawConversation> {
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
}

pub(super) fn parse_conversation(
    path: &std::path::Path,
    row: RawConversation,
) -> Result<JailedConversationRecord, StateError> {
    let company = ProjectSlug::parse(&row.1).map_err(|e| state::invalid(path, e))?;
    let procedure_id = SnippetId::parse(&row.2).map_err(|e| state::invalid(path, e))?;
    let principal_kind = PrincipalKind::parse(&row.3)
        .ok_or_else(|| state::invalid(path, format!("invalid principal_kind `{}`", row.3)))?;
    Ok(JailedConversationRecord {
        id: row.0,
        company,
        procedure_id,
        principal_kind,
        principal_id: row.4,
        verified_email: row.5,
        status: row.6,
        created_at: row.7,
        updated_at: row.8,
    })
}

pub(super) type RawStep = (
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

pub(super) fn row_to_raw_step(
    r: &instrukt_core::state_db::rusqlite::Row<'_>,
) -> instrukt_core::state_db::rusqlite::Result<RawStep> {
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
}

pub(super) fn parse_step(
    path: &std::path::Path,
    row: RawStep,
) -> Result<JailedStepRecord, StateError> {
    let company = ProjectSlug::parse(&row.5).map_err(|e| state::invalid(path, e))?;
    let procedure_id = SnippetId::parse(&row.6).map_err(|e| state::invalid(path, e))?;
    Ok(JailedStepRecord {
        id: row.0,
        conversation_id: row.1,
        turn_id: row.2,
        attempt: row.3,
        ordinal: row.4,
        company,
        procedure_id,
        verified_email: row.7,
        provider: row.8,
        model: row.9,
        tool_kind: row.10,
        tool_target: row.11,
        arguments_json: row.12,
        decision: row.13,
        outcome: row.14,
        result_text: row.15,
        created_at: row.16,
        completed_at: row.17,
    })
}

fn query_steps(
    helpdesk: &HelpdeskStore,
    filter_sql: &str,
    values: impl instrukt_core::state_db::rusqlite::Params,
) -> Result<Vec<JailedStepRecord>, StateError> {
    let sql = format!(
        "SELECT id, conversation_id, turn_id, attempt, ordinal, company, procedure_id,
                verified_email, provider, model, tool_kind, tool_target, arguments_json,
                decision, outcome, result_text, created_at, completed_at
         FROM helpdesk_steps {filter_sql}"
    );
    Ok(helpdesk
        .read(|conn, path| {
            let mut stmt = conn.prepare(&sql).map_err(state::sql(path))?;
            let raw_rows = stmt
                .query_map(values, row_to_raw_step)
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))?;
            let mut out = Vec::with_capacity(raw_rows.len());
            for row in raw_rows {
                out.push(parse_step(path, row)?);
            }
            Ok(out)
        })?
        .unwrap_or_default())
}

pub(super) fn row_to_turn(
    r: &instrukt_core::state_db::rusqlite::Row<'_>,
) -> instrukt_core::state_db::rusqlite::Result<JailedTurnRecord> {
    Ok(JailedTurnRecord {
        id: r.get(0)?,
        conversation_id: r.get(1)?,
        ordinal: r.get(2)?,
        request_id: r.get(3)?,
        verified_email: r.get(4)?,
        input_text: r.get(5)?,
        reply_text: r.get(6)?,
        provider: r.get(7)?,
        model: r.get(8)?,
        status: r.get(9)?,
        error_summary: r.get(10)?,
        created_at: r.get(11)?,
        completed_at: r.get(12)?,
    })
}

pub(crate) struct NewFailureEpisode<'a> {
    pub company: &'a ProjectSlug,
    pub slot_key: &'a str,
    pub kind: FailureEpisodeKind,
    pub provider: Option<&'a str>,
    pub summary: &'a str,
    pub now: Timestamp,
}

/// Opens a deduplicated failure episode for `(company, slot_key, kind)` in
/// `state/instrukt.db` and, when transitioning from absent or closed into
/// `open`, atomically records one `OperatorAttentionRequested` (`session: None`)
/// occurrence in the local event log.
/// Returns `Ok(Some(generation))` when a new alert was recorded, `Ok(None)` when
/// an open episode already suppressed duplicates.
pub(crate) fn open_failure_episode(
    home: &instrukt_core::home::Home,
    state: &RunnerState,
    episode_req: &NewFailureEpisode<'_>,
) -> Result<Option<i64>, StateError> {
    let NewFailureEpisode {
        company,
        slot_key,
        kind,
        provider,
        summary,
        now,
    } = *episode_req;
    let ts = now.to_string();
    let source = instrukt_core::machine::machine_id(home)
        .map(|id| id.to_string())
        .unwrap_or_else(|_| "local-computer".to_owned());
    state.write(|tx| {
        let path = state::db_path(tx);
        let existing: Option<(i64, String)> = tx
            .query_row(
                "SELECT generation, state FROM jailed_failure_episodes
                 WHERE company = ?1 AND slot_key = ?2 AND kind = ?3",
                params![company.as_str(), slot_key, kind.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(state::sql(&path))?;

        let new_generation = match existing {
            Some((_, current_state)) if current_state == "open" => {
                tx.execute(
                    "UPDATE jailed_failure_episodes
                     SET summary = ?4, updated_at = ?5
                     WHERE company = ?1 AND slot_key = ?2 AND kind = ?3",
                    params![company.as_str(), slot_key, kind.as_str(), summary, ts],
                )
                .map_err(state::sql(&path))?;
                return Ok(None);
            }
            Some((generation, _)) => {
                let next_gen = generation + 1;
                tx.execute(
                    "UPDATE jailed_failure_episodes
                     SET generation = ?4, state = 'open', provider = ?5, summary = ?6,
                         opened_at = ?7, closed_at = NULL, updated_at = ?7
                     WHERE company = ?1 AND slot_key = ?2 AND kind = ?3",
                    params![
                        company.as_str(),
                        slot_key,
                        kind.as_str(),
                        next_gen,
                        provider,
                        summary,
                        ts
                    ],
                )
                .map_err(state::sql(&path))?;
                next_gen
            }
            None => {
                tx.execute(
                    "INSERT INTO jailed_failure_episodes
                         (company, slot_key, kind, generation, state, provider, summary, opened_at, closed_at, updated_at)
                     VALUES (?1, ?2, ?3, 1, 'open', ?4, ?5, ?6, NULL, ?6)",
                    params![
                        company.as_str(),
                        slot_key,
                        kind.as_str(),
                        provider,
                        summary,
                        ts
                    ],
                )
                .map_err(state::sql(&path))?;
                1
            }
        };

        let episode = format!(
            "jailed:{}:{}:{}:g{new_generation}",
            company.as_str(),
            kind.as_str(),
            slot_key
        );
        let context = EmissionContext {
            source,
            time: now,
            project_owner: EventHomeOwner::Unresolved,
            caller_session: None,
        };
        match (OperatorAttentionRequested {
            session: None,
            role: None,
            home: Some(BindingHome::Company(company.clone())),
            episode,
            summary: summary.to_owned(),
            run_id: None,
            deep_link: None,
            computer_name: None,
        })
        .envelope(&context)
        {
            Ok(envelope) => {
                let _ = crate::event_log::record_on(tx, &envelope, EventScope::Local, now)
                    .map_err(|e| state::invalid(&path, e))?;
            }
            Err(error) => {
                tracing::warn!(
                    event = "jailed_failure_episode_envelope_failed",
                    company = %company,
                    slot_key = %slot_key,
                    kind = %kind.as_str(),
                    error = %error,
                    "failed to build OperatorAttentionRequested envelope for jailed failure episode"
                );
            }
        }
        Ok(Some(new_generation))
    })
}

/// Closes an open failure episode upon real provider recovery so a later
/// recurrence opens a fresh generation and raises a new alert.
pub(crate) fn close_failure_episode(
    state: &RunnerState,
    company: &ProjectSlug,
    slot_key: &str,
    kind: FailureEpisodeKind,
    now: Timestamp,
) -> Result<bool, StateError> {
    // Lock-free fast-path: healthy visitor turns never acquire
    // `state/writer.lock` or create `state/instrukt.db` when no matching
    // failure episode is open (ADR-0013 write/lock isolation).
    let has_open = state
        .read(|conn, path| {
            conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM jailed_failure_episodes
                     WHERE company = ?1 AND slot_key = ?2 AND kind = ?3 AND state = 'open'
                 )",
                params![company.as_str(), slot_key, kind.as_str()],
                |r| r.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false);
    if !has_open {
        return Ok(false);
    }
    let ts = now.to_string();
    state.write(|tx| {
        let path = state::db_path(tx);
        let changed = tx
            .execute(
                "UPDATE jailed_failure_episodes
                 SET state = 'closed', closed_at = ?4, updated_at = ?4
                 WHERE company = ?1 AND slot_key = ?2 AND kind = ?3 AND state = 'open'",
                params![company.as_str(), slot_key, kind.as_str(), ts],
            )
            .map_err(state::sql(&path))?;
        Ok(changed > 0)
    })
}

/// Reads all currently open jailed provider failure episodes for operator inspection.
pub fn open_failure_episodes(state: &RunnerState) -> Result<Vec<FailureEpisode>, StateError> {
    Ok(state
        .read(|conn, path| {
            let mut stmt = conn
                .prepare(
                    "SELECT company, slot_key, kind, generation, state, provider,
                            summary, opened_at, closed_at, updated_at
                     FROM jailed_failure_episodes
                     WHERE state = 'open'
                     ORDER BY opened_at ASC",
                )
                .map_err(state::sql(path))?;
            let raw_rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, String>(9)?,
                    ))
                })
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))?;
            let mut out = Vec::with_capacity(raw_rows.len());
            for row in raw_rows {
                let company = ProjectSlug::parse(&row.0).map_err(|e| state::invalid(path, e))?;
                let kind = FailureEpisodeKind::parse(&row.2)
                    .ok_or_else(|| state::invalid(path, format!("invalid kind `{}`", row.2)))?;
                out.push(FailureEpisode {
                    company,
                    slot_key: row.1,
                    kind,
                    generation: row.3,
                    state: row.4,
                    provider: row.5,
                    summary: row.6,
                    opened_at: row.7,
                    closed_at: row.8,
                    updated_at: row.9,
                });
            }
            Ok(out)
        })?
        .unwrap_or_default())
}
