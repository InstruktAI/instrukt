//! Forge-agnostic SQLite storage for pull-request co-review tables in
//! `state/instrukt.db` (`project/instrukt/spec/feature/work/state-database`,
//! schema v63): `review_gates`, `review_owner_approvals`, `review_pull_heads`,
//! and co-review `review:…` scopes in `github_surface_cursors`.
//!
//! All reads are lock-free WAL snapshots; all writes commit in short local
//! transactions under `state/writer.lock` strictly outside network, Git,
//! screening, or runtime I/O.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, Transaction, params};
use jiff::Timestamp;

use super::{_store, ReviewError};
use crate::work::_github_surfaces::compare_cursor_tuple;

/// Disjoint scope prefix isolating pull-request co-review cursors inside the
/// shared `github_surface_cursors` table from todo mention cursors.
pub(crate) const REVIEW_SCOPE_PREFIX: &str = "review:";

/// Why a pull request's owner gate is engaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateCause {
    OwnerAsked,
    OwnerInvolved,
}

impl GateCause {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OwnerAsked => "owner_asked",
            Self::OwnerInvolved => "owner_involved",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "owner_asked" => Some(Self::OwnerAsked),
            "owner_involved" => Some(Self::OwnerInvolved),
            _ => None,
        }
    }
}

/// One row of `review_gates`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewGateRecord {
    pub pull_request: u64,
    pub cause: GateCause,
    pub asked_by: Option<SessionRef>,
    pub owner_actor: Option<String>,
    pub source_ref: String,
    pub head_commit: CommitSha,
    pub involved_at: Timestamp,
    pub todo_id: Option<String>,
}

/// How an owner approval was established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerApprovalSourceKind {
    NativeReview,
    CommentWords,
    Carried,
}

impl OwnerApprovalSourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NativeReview => "native_review",
            Self::CommentWords => "comment_words",
            Self::Carried => "carried",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "native_review" => Some(Self::NativeReview),
            "comment_words" => Some(Self::CommentWords),
            "carried" => Some(Self::Carried),
            _ => None,
        }
    }
}

/// One row of `review_owner_approvals`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerApprovalRecord {
    pub pull_request: u64,
    pub head_commit: CommitSha,
    pub owner_actor: String,
    pub source_kind: OwnerApprovalSourceKind,
    pub source_ref: String,
    pub source_url: String,
    pub writers: Vec<String>,
    pub decision_words: String,
    pub carried_from_head: Option<CommitSha>,
    pub carried_by_session: Option<SessionRef>,
    pub recorded_at: Timestamp,
}

/// One row of `review_pull_heads`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullHeadRecord {
    pub pull_request: u64,
    pub head_commit: CommitSha,
    pub todo_id: Option<String>,
    pub observed_at: Timestamp,
}

/// One co-review row of `github_surface_cursors`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInputCursor {
    pub last_comment_key: String,
    pub last_comment_at: String,
}

fn parse_sha(text: &str, field: &str) -> Result<CommitSha, ReviewError> {
    CommitSha::parse(text).map_err(|_| ReviewError::Record(field.to_owned()))
}

fn parse_ts(text: &str, field: &str) -> Result<Timestamp, ReviewError> {
    text.parse()
        .map_err(|_| ReviewError::Record(field.to_owned()))
}

fn parse_session(text: &str, field: &str) -> Result<SessionRef, ReviewError> {
    SessionRef::parse(text).map_err(|_| ReviewError::Record(field.to_owned()))
}

fn decode_gate(
    row: &instrukt_core::state_db::rusqlite::Row<'_>,
) -> Result<ReviewGateRecord, ReviewError> {
    let pull_request: u64 = row.get(0)?;
    let cause_text: String = row.get(1)?;
    let asked_by: Option<String> = row.get(2)?;
    let owner_actor: Option<String> = row.get(3)?;
    let source_ref: String = row.get(4)?;
    let head_text: String = row.get(5)?;
    let involved_text: String = row.get(6)?;
    let todo_id: Option<String> = row.get(7)?;
    Ok(ReviewGateRecord {
        pull_request,
        cause: GateCause::parse(&cause_text)
            .ok_or_else(|| ReviewError::Record("review_gates.cause".into()))?,
        asked_by: asked_by
            .as_deref()
            .map(|s| parse_session(s, "review_gates.asked_by"))
            .transpose()?,
        owner_actor,
        source_ref,
        head_commit: parse_sha(&head_text, "review_gates.head_commit")?,
        involved_at: parse_ts(&involved_text, "review_gates.involved_at")?,
        todo_id,
    })
}

fn decode_owner_approval(
    row: &instrukt_core::state_db::rusqlite::Row<'_>,
) -> Result<OwnerApprovalRecord, ReviewError> {
    let pull_request: u64 = row.get(0)?;
    let head_text: String = row.get(1)?;
    let owner_actor: String = row.get(2)?;
    let source_kind_text: String = row.get(3)?;
    let source_ref: String = row.get(4)?;
    let source_url: String = row.get(5)?;
    let writers_json: String = row.get(6)?;
    let decision_words: String = row.get(7)?;
    let carried_from_head: Option<String> = row.get(8)?;
    let carried_by_session: Option<String> = row.get(9)?;
    let recorded_text: String = row.get(10)?;
    let writers: Vec<String> = serde_json::from_str(&writers_json)
        .map_err(|_| ReviewError::Record("review_owner_approvals.writers".into()))?;
    Ok(OwnerApprovalRecord {
        pull_request,
        head_commit: parse_sha(&head_text, "review_owner_approvals.head_commit")?,
        owner_actor,
        source_kind: OwnerApprovalSourceKind::parse(&source_kind_text)
            .ok_or_else(|| ReviewError::Record("review_owner_approvals.source_kind".into()))?,
        source_ref,
        source_url,
        writers,
        decision_words,
        carried_from_head: carried_from_head
            .as_deref()
            .map(|s| parse_sha(s, "review_owner_approvals.carried_from_head"))
            .transpose()?,
        carried_by_session: carried_by_session
            .as_deref()
            .map(|s| parse_session(s, "review_owner_approvals.carried_by_session"))
            .transpose()?,
        recorded_at: parse_ts(&recorded_text, "review_owner_approvals.recorded_at")?,
    })
}

fn decode_pull_head(
    row: &instrukt_core::state_db::rusqlite::Row<'_>,
) -> Result<PullHeadRecord, ReviewError> {
    let pull_request: u64 = row.get(0)?;
    let head_text: String = row.get(1)?;
    let todo_id: Option<String> = row.get(2)?;
    let observed_text: String = row.get(3)?;
    Ok(PullHeadRecord {
        pull_request,
        head_commit: parse_sha(&head_text, "review_pull_heads.head_commit")?,
        todo_id,
        observed_at: parse_ts(&observed_text, "review_pull_heads.observed_at")?,
    })
}

pub(crate) fn load_gate(
    conn: &Connection,
    project: &ProjectSlug,
    pull_request: u64,
) -> Result<Option<ReviewGateRecord>, ReviewError> {
    conn.query_row(
        "SELECT pull_request, cause, asked_by, owner_actor, source_ref, head_commit, involved_at, todo_id
         FROM review_gates WHERE project = ?1 AND pull_request = ?2",
        params![project.as_str(), pull_request],
        |row| Ok(decode_gate(row)),
    )
    .optional()?
    .transpose()
}

pub(crate) fn load_gates(
    conn: &Connection,
    project: &ProjectSlug,
) -> Result<Vec<ReviewGateRecord>, ReviewError> {
    let mut stmt = conn.prepare(
        "SELECT pull_request, cause, asked_by, owner_actor, source_ref, head_commit, involved_at, todo_id
         FROM review_gates WHERE project = ?1 ORDER BY pull_request",
    )?;
    let rows = stmt
        .query_map(params![project.as_str()], |row| Ok(decode_gate(row)))?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().collect()
}

pub(crate) fn load_owner_approval(
    conn: &Connection,
    project: &ProjectSlug,
    pull_request: u64,
    head_commit: &CommitSha,
) -> Result<Option<OwnerApprovalRecord>, ReviewError> {
    conn.query_row(
        "SELECT pull_request, head_commit, owner_actor, source_kind, source_ref, source_url,
                writers, decision_words, carried_from_head, carried_by_session, recorded_at
         FROM review_owner_approvals
         WHERE project = ?1 AND pull_request = ?2 AND head_commit = ?3",
        params![project.as_str(), pull_request, head_commit.as_str()],
        |row| Ok(decode_owner_approval(row)),
    )
    .optional()?
    .transpose()
}

pub(crate) fn load_owner_approvals(
    conn: &Connection,
    project: &ProjectSlug,
) -> Result<Vec<OwnerApprovalRecord>, ReviewError> {
    let mut stmt = conn.prepare(
        "SELECT pull_request, head_commit, owner_actor, source_kind, source_ref, source_url,
                writers, decision_words, carried_from_head, carried_by_session, recorded_at
         FROM review_owner_approvals WHERE project = ?1 ORDER BY pull_request, head_commit",
    )?;
    let rows = stmt
        .query_map(params![project.as_str()], |row| {
            Ok(decode_owner_approval(row))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().collect()
}

pub(crate) fn load_owner_approvals_for_pull(
    conn: &Connection,
    project: &ProjectSlug,
    pull_request: u64,
) -> Result<Vec<OwnerApprovalRecord>, ReviewError> {
    let mut stmt = conn.prepare(
        "SELECT pull_request, head_commit, owner_actor, source_kind, source_ref, source_url,
                writers, decision_words, carried_from_head, carried_by_session, recorded_at
         FROM review_owner_approvals
         WHERE project = ?1 AND pull_request = ?2
         ORDER BY head_commit",
    )?;
    let rows = stmt
        .query_map(params![project.as_str(), pull_request], |row| {
            Ok(decode_owner_approval(row))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().collect()
}

pub(crate) fn load_pull_heads(
    conn: &Connection,
    project: &ProjectSlug,
) -> Result<Vec<PullHeadRecord>, ReviewError> {
    let mut stmt = conn.prepare(
        "SELECT pull_request, head_commit, todo_id, observed_at
         FROM review_pull_heads WHERE project = ?1 ORDER BY pull_request, head_commit",
    )?;
    let rows = stmt
        .query_map(params![project.as_str()], |row| Ok(decode_pull_head(row)))?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter().collect()
}

pub(crate) fn load_input_cursor(
    conn: &Connection,
    project: &ProjectSlug,
    pull_request: u64,
    scope_key: &str,
) -> Result<Option<ReviewInputCursor>, ReviewError> {
    conn.query_row(
        "SELECT last_comment_key, last_comment_at FROM github_surface_cursors
         WHERE project = ?1 AND number = ?2 AND scope_key = ?3",
        params![project.as_str(), pull_request, scope_key],
        |row| {
            Ok(ReviewInputCursor {
                last_comment_key: row.get(0)?,
                last_comment_at: row.get(1)?,
            })
        },
    )
    .optional()
    .map_err(ReviewError::from)
}

pub(crate) fn upsert_gate(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    gate: &ReviewGateRecord,
) -> Result<(), ReviewError> {
    tx.execute(
        "INSERT INTO review_gates
            (project, pull_request, cause, asked_by, owner_actor, source_ref, head_commit, involved_at, todo_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(project, pull_request) DO UPDATE SET
            todo_id = COALESCE(review_gates.todo_id, excluded.todo_id)",
        params![
            project.as_str(),
            gate.pull_request,
            gate.cause.as_str(),
            gate.asked_by.as_ref().map(ToString::to_string),
            gate.owner_actor.as_deref(),
            gate.source_ref.as_str(),
            gate.head_commit.as_str(),
            gate.involved_at.to_string(),
            gate.todo_id.as_deref(),
        ],
    )?;
    Ok(())
}

pub(crate) fn upsert_owner_approval(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    approval: &OwnerApprovalRecord,
) -> Result<(), ReviewError> {
    let writers_json = serde_json::to_string(&approval.writers)
        .map_err(|err| ReviewError::Record(err.to_string()))?;
    tx.execute(
        "INSERT INTO review_owner_approvals
            (project, pull_request, head_commit, owner_actor, source_kind, source_ref, source_url,
             writers, decision_words, carried_from_head, carried_by_session, recorded_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(project, pull_request, head_commit) DO NOTHING",
        params![
            project.as_str(),
            approval.pull_request,
            approval.head_commit.as_str(),
            approval.owner_actor.as_str(),
            approval.source_kind.as_str(),
            approval.source_ref.as_str(),
            approval.source_url.as_str(),
            writers_json,
            approval.decision_words.as_str(),
            approval.carried_from_head.as_ref().map(CommitSha::as_str),
            approval
                .carried_by_session
                .as_ref()
                .map(ToString::to_string),
            approval.recorded_at.to_string(),
        ],
    )?;
    Ok(())
}

pub(crate) fn upsert_pull_head(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    record: &PullHeadRecord,
) -> Result<(), ReviewError> {
    tx.execute(
        "INSERT INTO review_pull_heads (project, pull_request, head_commit, todo_id, observed_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(project, pull_request, head_commit) DO UPDATE SET
            todo_id = COALESCE(review_pull_heads.todo_id, excluded.todo_id),
            observed_at = CASE
                WHEN excluded.observed_at > review_pull_heads.observed_at THEN excluded.observed_at
                ELSE review_pull_heads.observed_at
            END",
        params![
            project.as_str(),
            record.pull_request,
            record.head_commit.as_str(),
            record.todo_id.as_deref(),
            record.observed_at.to_string(),
        ],
    )?;
    Ok(())
}

pub(crate) fn advance_input_cursor(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    pull_request: u64,
    scope_key: &str,
    last_comment_key: &str,
    last_comment_at: &str,
) -> Result<(), ReviewError> {
    let existing = load_input_cursor(tx, project, pull_request, scope_key)?;
    if let Some(prev) = existing
        && compare_cursor_tuple(
            last_comment_at,
            last_comment_key,
            &prev.last_comment_at,
            &prev.last_comment_key,
        ) != Ordering::Greater
    {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO github_surface_cursors
            (project, number, scope_key, last_comment_key, last_comment_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(project, number, scope_key) DO UPDATE SET
            last_comment_key = excluded.last_comment_key,
            last_comment_at = excluded.last_comment_at",
        params![
            project.as_str(),
            pull_request,
            scope_key,
            last_comment_key,
            last_comment_at,
        ],
    )?;
    Ok(())
}

/// Whether `pull_request` is owner-gated (either `review.owner_approval: true`
/// or a `review_gates` row exists for `(project, pull_request)`).
pub(crate) fn is_pull_owner_gated(
    conn: &Connection,
    project: &ProjectSlug,
    pull_request: u64,
    owner_approval_setting: bool,
) -> Result<bool, ReviewError> {
    if owner_approval_setting {
        return Ok(true);
    }
    Ok(load_gate(conn, project, pull_request)?.is_some())
}

/// Whether `head` on `pull_request` is held by an unsatisfied owner gate
/// (read lock-free).
pub fn head_lacks_owner_approval(
    home: &Home,
    project: &ProjectSlug,
    pull_request: u64,
    head: &CommitSha,
    owner_approval_setting: bool,
) -> Result<bool, ReviewError> {
    let Some(conn) = _store::reader(home)? else {
        return Ok(owner_approval_setting);
    };
    if !is_pull_owner_gated(&conn, project, pull_request, owner_approval_setting)? {
        return Ok(false);
    }
    Ok(load_owner_approval(&conn, project, pull_request, head)?.is_none())
}

/// Returns `(owner_gated, approved_heads)` for a pull request, read lock-free
/// for raw evidence construction (`TodoEvidence.owner_gate`).
pub(crate) fn pull_owner_gate_facts(
    home: &Home,
    project: &ProjectSlug,
    pull_request: u64,
    owner_approval_setting: bool,
) -> Result<(bool, BTreeSet<CommitSha>), ReviewError> {
    let Some(conn) = _store::reader(home)? else {
        return Ok((owner_approval_setting, BTreeSet::new()));
    };
    let owner_gated = is_pull_owner_gated(&conn, project, pull_request, owner_approval_setting)?;
    let approved_heads = load_owner_approvals_for_pull(&conn, project, pull_request)?
        .into_iter()
        .map(|row| row.head_commit)
        .collect();
    Ok((owner_gated, approved_heads))
}

/// Finds the todo linked to `pull_request` in `reflections` (lock-free).
pub(crate) fn todo_id_for_pull(
    home: &Home,
    project: &ProjectSlug,
    pull_request: u64,
) -> Result<Option<(String, instrukt_core::ids::TodoSlug)>, ReviewError> {
    let Some(conn) = _store::reader(home)? else {
        return Ok(None);
    };
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT t.id, t.slug FROM reflections r
             JOIN todos t ON t.id = r.todo_id
             WHERE t.project = ?1 AND r.pull_number = ?2 AND t.status != 'removed'
             ORDER BY t.created_at DESC LIMIT 1",
            params![project.as_str(), pull_request],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(id, slug)| {
        let slug = instrukt_core::ids::TodoSlug::parse(&slug)
            .map_err(|_| ReviewError::Record("todos.slug".into()))?;
        Ok((id, slug))
    })
    .transpose()
}

/// Pull request numbers linked to non-terminal todos (`status NOT IN
/// ('delivered', 'removed')`) for `project`.
pub(crate) fn active_todo_pulls(
    conn: &Connection,
    project: &ProjectSlug,
) -> Result<BTreeSet<u64>, ReviewError> {
    let mut stmt = conn.prepare(
        "SELECT r.pull_number FROM reflections r
         JOIN todos t ON t.id = r.todo_id
         WHERE t.project = ?1 AND r.pull_number IS NOT NULL
           AND t.status NOT IN ('delivered', 'removed')",
    )?;
    let rows = stmt
        .query_map(params![project.as_str()], |row| row.get::<_, u64>(0))?
        .collect::<Result<BTreeSet<_>, _>>()?;
    Ok(rows)
}

/// Retires co-review commit history aged past retention (`state-database`,
/// `review_gates`, `review_owner_approvals`, `review_pull_heads`).
///
/// Never erases a pull request's owner gate while that pull request still has
/// any remaining unmerged/live head in `review_pull_heads`.
pub(super) fn retire_commit_history(
    tx: &Transaction<'_>,
    cutoff: Timestamp,
    aged: &super::_store::Aged,
) -> Result<(), ReviewError> {
    let cutoff = cutoff.to_string();
    let mut affected_pulls: BTreeSet<(String, u64)> = BTreeSet::new();

    for (project, commit) in &aged.contained {
        {
            let mut stmt = tx.prepare(
                "SELECT pull_request FROM review_pull_heads WHERE project = ?1 AND head_commit = ?2",
            )?;
            for pr in stmt
                .query_map(params![project.as_str(), commit.as_str()], |row| {
                    row.get::<_, u64>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?
            {
                affected_pulls.insert((project.as_str().to_owned(), pr));
            }
        }
        tx.execute(
            "DELETE FROM review_pull_heads WHERE project = ?1 AND head_commit = ?2",
            params![project.as_str(), commit.as_str()],
        )?;
        tx.execute(
            "DELETE FROM review_owner_approvals WHERE project = ?1 AND head_commit = ?2",
            params![project.as_str(), commit.as_str()],
        )?;
    }

    for (project, commit) in &aged.unreached {
        {
            let mut stmt = tx.prepare(
                "SELECT pull_request FROM review_pull_heads
                 WHERE project = ?1 AND head_commit = ?2 AND observed_at < ?3",
            )?;
            for pr in stmt
                .query_map(params![project.as_str(), commit.as_str(), cutoff], |row| {
                    row.get::<_, u64>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?
            {
                affected_pulls.insert((project.as_str().to_owned(), pr));
            }
        }
        tx.execute(
            "DELETE FROM review_pull_heads WHERE project = ?1 AND head_commit = ?2 AND observed_at < ?3",
            params![project.as_str(), commit.as_str(), cutoff],
        )?;
        tx.execute(
            "DELETE FROM review_owner_approvals WHERE project = ?1 AND head_commit = ?2",
            params![project.as_str(), commit.as_str()],
        )?;
    }

    for (project, commit) in &aged.contained {
        tx.execute(
            "DELETE FROM review_gates
             WHERE project = ?1 AND head_commit = ?2
               AND NOT EXISTS (
                   SELECT 1 FROM review_pull_heads h
                   WHERE h.project = review_gates.project
                     AND h.pull_request = review_gates.pull_request
               )",
            params![project.as_str(), commit.as_str()],
        )?;
    }
    for (project, commit) in &aged.unreached {
        tx.execute(
            "DELETE FROM review_gates
             WHERE project = ?1 AND head_commit = ?2 AND involved_at < ?3
               AND NOT EXISTS (
                   SELECT 1 FROM review_pull_heads h
                   WHERE h.project = review_gates.project
                     AND h.pull_request = review_gates.pull_request
               )",
            params![project.as_str(), commit.as_str(), cutoff],
        )?;
    }
    for (project, pr) in &affected_pulls {
        tx.execute(
            "DELETE FROM review_gates
             WHERE project = ?1 AND pull_request = ?2
               AND NOT EXISTS (
                   SELECT 1 FROM review_pull_heads h
                   WHERE h.project = review_gates.project
                     AND h.pull_request = review_gates.pull_request
               )",
            params![project.as_str(), pr],
        )?;
    }
    Ok(())
}

/// Prunes pull-request heads contained in the canonical branch, retires gates
/// whose heads have all reached the canonical branch, and prunes input cursors
/// for closed or merged pull requests (`state-database`).
pub(crate) fn prune_contained_and_closed(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    contained_heads: &[CommitSha],
    keep_pulls: &BTreeSet<u64>,
) -> Result<(), ReviewError> {
    let mut affected_pulls: BTreeSet<u64> = BTreeSet::new();
    for head in contained_heads {
        {
            let mut stmt = tx.prepare(
                "SELECT pull_request FROM review_pull_heads WHERE project = ?1 AND head_commit = ?2",
            )?;
            for pr in stmt
                .query_map(params![project.as_str(), head.as_str()], |row| {
                    row.get::<_, u64>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?
            {
                affected_pulls.insert(pr);
            }
        }
        tx.execute(
            "DELETE FROM review_pull_heads WHERE project = ?1 AND head_commit = ?2",
            params![project.as_str(), head.as_str()],
        )?;
        tx.execute(
            "DELETE FROM review_gates
             WHERE project = ?1 AND head_commit = ?2
               AND NOT EXISTS (
                   SELECT 1 FROM review_pull_heads h
                   WHERE h.project = review_gates.project
                     AND h.pull_request = review_gates.pull_request
               )",
            params![project.as_str(), head.as_str()],
        )?;
    }
    for pr in affected_pulls {
        tx.execute(
            "DELETE FROM review_gates
             WHERE project = ?1 AND pull_request = ?2
               AND NOT EXISTS (
                   SELECT 1 FROM review_pull_heads h
                   WHERE h.project = review_gates.project
                     AND h.pull_request = review_gates.pull_request
               )",
            params![project.as_str(), pr],
        )?;
    }
    let cursor_pulls: Vec<u64> = {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT number FROM github_surface_cursors
             WHERE project = ?1 AND substr(scope_key, 1, length(?2)) = ?2",
        )?;
        stmt.query_map(params![project.as_str(), REVIEW_SCOPE_PREFIX], |row| {
            row.get::<_, u64>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?
    };
    for pr in cursor_pulls {
        if !keep_pulls.contains(&pr) {
            tx.execute(
                "DELETE FROM github_surface_cursors
                 WHERE project = ?1 AND number = ?2 AND substr(scope_key, 1, length(?3)) = ?3",
                params![project.as_str(), pr, REVIEW_SCOPE_PREFIX],
            )?;
        }
    }
    Ok(())
}

/// Commits referenced by co-review tables whose timestamps aged past `cutoff`.
fn aged_coreview_commits(
    conn: &Connection,
    project: &ProjectSlug,
    cutoff: Timestamp,
) -> Result<Vec<CommitSha>, ReviewError> {
    let cutoff = cutoff.to_string();
    let mut stmt = conn.prepare(
        "SELECT head_commit FROM review_owner_approvals WHERE project = ?1 AND recorded_at < ?2
         UNION SELECT head_commit FROM review_gates WHERE project = ?1 AND involved_at < ?2
         UNION SELECT head_commit FROM review_pull_heads WHERE project = ?1 AND observed_at < ?2",
    )?;
    let rows = stmt
        .query_map(params![project.as_str(), cutoff], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.iter()
        .map(|sha| CommitSha::parse(sha).map_err(|_| ReviewError::Record("commit".into())))
        .collect()
}

/// Prunes co-review pull-head associations and owner gates whose commits have
/// reached the canonical branch, prunes `review_input_cursors` and `coreview:*`
/// validators for closed or merged pull requests, and retires aged co-review
/// commit history past the retention window (`state-database`).
///
/// Runs all Git ancestry queries outside `state/writer.lock`, then commits
/// table prunes and retirement in one short WAL transaction. Invoked by both
/// automatic-review publication passes (`review.automatic = true`) and
/// todo-only reflection passes (`review.automatic = false`).
pub fn maintain_coreview_lifecycle(
    home: &Home,
    project: &super::ReviewProject,
    open_pulls: &BTreeSet<u64>,
    closed_pulls: &BTreeSet<u64>,
    now: Timestamp,
) -> Result<(), ReviewError> {
    maintain_coreview_lifecycle_inner(home, project, open_pulls, closed_pulls, Some(now))
}

/// Prunes co-review pull-head associations and owner gates whose commits have
/// reached the canonical branch, plus `review_input_cursors` and `coreview:*`
/// validators for closed or merged pull requests (`state-database`).
///
/// Runs all Git ancestry queries outside `state/writer.lock`, then commits
/// table prunes in one short WAL transaction.
pub fn prune_coreview_state(
    home: &Home,
    project: &super::ReviewProject,
    open_pulls: &BTreeSet<u64>,
) -> Result<(), ReviewError> {
    maintain_coreview_lifecycle_inner(home, project, open_pulls, &BTreeSet::new(), None)
}

fn maintain_coreview_lifecycle_inner(
    home: &Home,
    project: &super::ReviewProject,
    open_pulls: &BTreeSet<u64>,
    closed_pulls: &BTreeSet<u64>,
    retire_at: Option<Timestamp>,
) -> Result<(), ReviewError> {
    let Some(conn) = _store::reader(home)? else {
        return Ok(());
    };
    let pull_heads = load_pull_heads(&conn, &project.slug)?;
    let gates = load_gates(&conn, &project.slug)?;
    let active_todo_pulls = active_todo_pulls(&conn, &project.slug)?;
    let cutoff = retire_at.map(super::retention_cutoff);
    let aged_commits = match cutoff {
        Some(cutoff) => aged_coreview_commits(&conn, &project.slug, cutoff)?,
        None => Vec::new(),
    };
    drop(conn);

    let mut unique_heads: BTreeSet<CommitSha> =
        pull_heads.iter().map(|h| h.head_commit.clone()).collect();
    unique_heads.extend(gates.iter().map(|g| g.head_commit.clone()));

    let mut contained_set: BTreeSet<CommitSha> = BTreeSet::new();
    let mut aged = _store::Aged::default();
    if !unique_heads.is_empty() || !aged_commits.is_empty() {
        match project.canonical() {
            Ok(canonical) => {
                for head in &unique_heads {
                    match project.holds(head) {
                        Ok(true) => match project.contains(head.as_str(), &canonical) {
                            Ok(true) => {
                                contained_set.insert(head.clone());
                            }
                            Ok(false) => {}
                            Err(error) => {
                                tracing::warn!(
                                    event = "coreview_prune_ancestry_failed",
                                    project = %project.slug,
                                    head = %head,
                                    error = %error
                                );
                            }
                        },
                        Ok(false) => {}
                        Err(error) => {
                            tracing::warn!(
                                event = "coreview_prune_ancestry_failed",
                                project = %project.slug,
                                head = %head,
                                error = %error
                            );
                        }
                    }
                }
                for commit in &aged_commits {
                    match project.holds(commit) {
                        Ok(false) => {
                            aged.unreached.push((project.slug.clone(), commit.clone()));
                        }
                        Ok(true) => match project.contains(commit.as_str(), &canonical) {
                            Ok(true) => {
                                aged.contained.push((project.slug.clone(), commit.clone()));
                            }
                            Ok(false) => match project.reached(commit) {
                                Ok(false) => {
                                    aged.unreached.push((project.slug.clone(), commit.clone()));
                                }
                                Ok(true) => {}
                                Err(error) => {
                                    tracing::warn!(
                                        event = "coreview_retire_ancestry_failed",
                                        project = %project.slug,
                                        head = %commit,
                                        error = %error
                                    );
                                }
                            },
                            Err(error) => {
                                tracing::warn!(
                                    event = "coreview_retire_ancestry_failed",
                                    project = %project.slug,
                                    head = %commit,
                                    error = %error
                                );
                            }
                        },
                        Err(error) => {
                            tracing::warn!(
                                event = "coreview_retire_ancestry_failed",
                                project = %project.slug,
                                head = %commit,
                                error = %error
                            );
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(
                    event = "coreview_prune_canonical_unavailable",
                    project = %project.slug,
                    error = %error
                );
            }
        }
    }

    let mut keep_pulls: BTreeSet<u64> = BTreeSet::new();
    for pr in open_pulls.iter().copied().chain(
        active_todo_pulls
            .into_iter()
            .filter(|pr| !closed_pulls.contains(pr)),
    ) {
        let pr_heads: Vec<&CommitSha> = pull_heads
            .iter()
            .filter(|h| h.pull_request == pr)
            .map(|h| &h.head_commit)
            .collect();
        let all_contained =
            !pr_heads.is_empty() && pr_heads.iter().all(|h| contained_set.contains(*h));
        if !all_contained {
            keep_pulls.insert(pr);
        }
    }

    let contained_heads: Vec<CommitSha> = contained_set.into_iter().collect();
    let mut db = _store::open(home)?;
    db.write(|tx| {
        prune_contained_and_closed(tx, &project.slug, &contained_heads, &keep_pulls)?;
        if let Some(cutoff) = cutoff
            && (!aged.contained.is_empty() || !aged.unreached.is_empty())
        {
            retire_commit_history(tx, cutoff, &aged)?;
        }
        Ok::<_, ReviewError>(())
    })?;
    drop(db);

    let keep_validator_keys: BTreeSet<String> = keep_pulls
        .iter()
        .flat_map(|&pr| {
            instrukt_runner::events::CoreviewSurface::ALL
                .into_iter()
                .map(move |surface| super::_coreview::coreview_validator_key(pr, surface))
        })
        .collect();
    let validators = instrukt_runner::validators::RequestValidators::for_home(home);
    match validators.load_prefix(
        &project.slug,
        instrukt_runner::validators::SURFACE_REVIEW_PREFIX,
    ) {
        Ok(loaded) if loaded.keys().any(|k| !keep_validator_keys.contains(k)) => {
            if let Err(error) = validators.prune_prefix(
                &project.slug,
                instrukt_runner::validators::SURFACE_REVIEW_PREFIX,
                &keep_validator_keys,
            ) {
                tracing::warn!(
                    event = "coreview_validator_prune_failed",
                    project = %project.slug,
                    error = %error
                );
            }
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(
                event = "coreview_validator_prune_failed",
                project = %project.slug,
                error = %error
            );
        }
    }
    Ok(())
}
