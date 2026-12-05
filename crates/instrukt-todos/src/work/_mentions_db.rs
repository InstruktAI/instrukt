//! Primary-store (`state/instrukt.db` v49) persistence for `work`-owned
//! GitHub-mention bookkeeping (`github_mention_surfaces`,
//! `github_mentions_seen`, `github_mention_cursors`, `github_mention_dedupe`).
//!
//! Reads run lock-free via WAL snapshot (`StateRead`). Writes run inside short
//! local SQLite transactions under `state/writer.lock` (`StateDb`), never
//! spanning GitHub REST/GraphQL or LLM screening network I/O (Issue #106).

use std::collections::BTreeSet;
use std::path::Path;

use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, Transaction, params};
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use jiff::Timestamp;

use super::_error::WorkError;

/// Handling outcome recorded in `github_mentions_seen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionOutcome {
    HandedOver,
    FixedReply,
    CollaboratorsOnly,
    IgnoredBot,
}

impl MentionOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HandedOver => "handed_over",
            Self::FixedReply => "fixed_reply",
            Self::CollaboratorsOnly => "collaborators_only",
            Self::IgnoredBot => "ignored_bot",
        }
    }
}

/// Closed 2-variant discriminator for `github_mention_dedupe`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupeKind {
    CollaboratorsOnly,
    ScreeningEscalation,
}

impl DedupeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CollaboratorsOnly => "collaborators_only",
            Self::ScreeningEscalation => "screening_escalation",
        }
    }
}

/// Conditional HTTP validators persisted for one `(todo_id, surface_kind)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SurfaceValidator {
    pub etag: Option<String>,
    pub since_ts: Option<String>,
}

/// Last handed-over mention comment on a thread, bounding prior context on the
/// next waking mention (`SC-10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadCursor {
    pub last_comment_key: String,
    pub last_comment_at: String,
}

/// Owned seen-mention receipt committed in a short local transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenReceipt {
    pub todo_id: String,
    pub comment_key: String,
    pub target_number: u64,
    pub thread_key: String,
    pub comment_created_at: String,
    pub outcome: MentionOutcome,
    pub now: Timestamp,
}

/// Owned deduplication receipt for `github_mention_dedupe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupeReceipt {
    pub todo_id: String,
    pub kind: DedupeKind,
    pub target_number: u64,
    pub dedupe_key: String,
    pub now: Timestamp,
}

/// Owned surface validator update for `github_mention_surfaces`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceUpdate {
    pub todo_id: String,
    pub surface_kind: String,
    pub target_number: u64,
    pub validator: SurfaceValidator,
    pub now: Timestamp,
}

/// Confirmed waking-mention handover committed atomically with its thread
/// cursor after runner commits `runtime_inputs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoverConfirmation {
    pub todo_id: String,
    pub comment_key: String,
    pub target_number: u64,
    pub thread_key: String,
    pub comment_created_at: String,
    pub now: Timestamp,
}

/// Lock-free WAL snapshot read of every seen `comment_key` for `todo_id`.
pub(super) fn all_seen_keys(home: &Home, todo_id: &str) -> Result<BTreeSet<String>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(BTreeSet::new());
    };
    let path = db.path();
    let mut stmt = db
        .conn()
        .prepare("SELECT comment_key FROM github_mentions_seen WHERE todo_id = ?1")
        .map_err(StateDbError::sqlite(path))?;
    let rows = stmt
        .query_map(params![todo_id], |row| row.get::<_, String>(0))
        .map_err(StateDbError::sqlite(path))?
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(StateDbError::sqlite(path))?;
    Ok(rows)
}

/// Lock-free check whether `comment_key` was previously handed over to the
/// orchestrator for `todo_id`.
pub(super) fn is_handed_over(
    home: &Home,
    todo_id: &str,
    comment_key: &str,
) -> Result<bool, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(false);
    };
    let outcome: Option<String> = db
        .conn()
        .query_row(
            "SELECT outcome FROM github_mentions_seen WHERE todo_id = ?1 AND comment_key = ?2",
            params![todo_id, comment_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(db.path()))?;
    Ok(outcome.as_deref() == Some(MentionOutcome::HandedOver.as_str()))
}

/// Lock-free WAL read of conditional validators for `(todo_id, surface_kind)`.
/// Returns `None` when the stored row targets a different issue/PR number.
pub(super) fn surface_validator(
    home: &Home,
    todo_id: &str,
    surface_kind: &str,
    target_number: u64,
) -> Result<Option<SurfaceValidator>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(None);
    };
    let row: Option<(u64, Option<String>, Option<String>)> = db
        .conn()
        .query_row(
            "SELECT target_number, etag, since_ts FROM github_mention_surfaces
             WHERE todo_id = ?1 AND surface_kind = ?2",
            params![todo_id, surface_kind],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(StateDbError::sqlite(db.path()))?;
    Ok(row.and_then(|(stored_target, etag, since_ts)| {
        (stored_target == target_number).then_some(SurfaceValidator { etag, since_ts })
    }))
}

/// Lock-free WAL read of the per-thread waking context cursor.
pub(super) fn thread_cursor(
    home: &Home,
    todo_id: &str,
    thread_key: &str,
) -> Result<Option<ThreadCursor>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(None);
    };
    db.conn()
        .query_row(
            "SELECT last_comment_key, last_comment_at FROM github_mention_cursors
             WHERE todo_id = ?1 AND thread_key = ?2",
            params![todo_id, thread_key],
            |row| {
                Ok(ThreadCursor {
                    last_comment_key: row.get(0)?,
                    last_comment_at: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(StateDbError::sqlite(db.path()))
        .map_err(WorkError::from)
}

/// Lock-free WAL check whether a deduplication row already exists.
pub(super) fn dedupe_exists(
    home: &Home,
    todo_id: &str,
    kind: DedupeKind,
    target_number: u64,
    dedupe_key: &str,
) -> Result<bool, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(false);
    };
    let found: Option<i64> = db
        .conn()
        .query_row(
            "SELECT 1 FROM github_mention_dedupe
             WHERE todo_id = ?1 AND kind = ?2 AND target_number = ?3 AND dedupe_key = ?4",
            params![todo_id, kind.as_str(), target_number, dedupe_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(db.path()))?;
    Ok(found.is_some())
}

/// Lock-free WAL check whether `todo_id` has an open withdrawal intent.
pub(super) fn has_withdrawal_intent(home: &Home, todo_id: &str) -> Result<bool, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(false);
    };
    let found: Option<i64> = db
        .conn()
        .query_row(
            "SELECT 1 FROM withdrawal_intents WHERE todo_id = ?1",
            params![todo_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(db.path()))?;
    Ok(found.is_some())
}

/// Lock-free WAL check whether `todo_id` is still present, live (neither
/// `delivered` nor `removed`), and free of an open withdrawal intent.
pub(super) fn todo_accepts_waking_mention(home: &Home, todo_id: &str) -> Result<bool, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(false);
    };
    let found: Option<i64> = db
        .conn()
        .query_row(
            "SELECT 1 FROM todos t
             WHERE t.id = ?1
               AND t.status NOT IN ('delivered', 'removed')
               AND NOT EXISTS (
                   SELECT 1 FROM withdrawal_intents w WHERE w.todo_id = t.id
               )",
            params![todo_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(db.path()))?;
    Ok(found.is_some())
}

/// Whether `todos` still holds a row for `todo_id` inside `tx`.
pub(super) fn todo_exists_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    todo_id: &str,
) -> Result<bool, WorkError> {
    let found: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM todos WHERE id = ?1",
            params![todo_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?;
    Ok(found.is_some())
}

fn has_withdrawal_intent_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    todo_id: &str,
) -> Result<bool, WorkError> {
    let found: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM withdrawal_intents WHERE todo_id = ?1",
            params![todo_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?;
    Ok(found.is_some())
}

/// Inserts or updates a `github_mentions_seen` receipt inside `tx` if the
/// owning `todos` row still exists (never gated on `todos.revision`).
pub(super) fn record_seen_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    receipt: &SeenReceipt,
) -> Result<bool, WorkError> {
    if !todo_exists_in_tx(tx, path, &receipt.todo_id)? {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO github_mentions_seen
            (todo_id, comment_key, target_number, thread_key, outcome, comment_created_at, recorded_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(todo_id, comment_key) DO UPDATE SET
            outcome = excluded.outcome,
            recorded_at = excluded.recorded_at",
        params![
            receipt.todo_id,
            receipt.comment_key,
            receipt.target_number,
            receipt.thread_key,
            receipt.outcome.as_str(),
            receipt.comment_created_at,
            receipt.now.to_string(),
        ],
    )
    .map_err(StateDbError::sqlite(path))?;
    Ok(true)
}

/// Monotonically advances `github_mention_cursors` for `(todo_id, thread_key)`
/// inside `tx`. Called exclusively on confirmed waking-mention handovers.
pub(super) fn record_cursor_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    handover: &HandoverConfirmation,
) -> Result<bool, WorkError> {
    if !todo_exists_in_tx(tx, path, &handover.todo_id)? {
        return Ok(false);
    }
    let advance = match tx
        .query_row(
            "SELECT last_comment_at FROM github_mention_cursors
             WHERE todo_id = ?1 AND thread_key = ?2",
            params![handover.todo_id, handover.thread_key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?
    {
        None => true,
        Some(existing) => handover.comment_created_at.as_str() >= existing.as_str(),
    };
    if advance {
        tx.execute(
            "INSERT INTO github_mention_cursors
                (todo_id, thread_key, last_comment_key, last_comment_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(todo_id, thread_key) DO UPDATE SET
                last_comment_key = excluded.last_comment_key,
                last_comment_at = excluded.last_comment_at,
                updated_at = excluded.updated_at",
            params![
                handover.todo_id,
                handover.thread_key,
                handover.comment_key,
                handover.comment_created_at,
                handover.now.to_string(),
            ],
        )
        .map_err(StateDbError::sqlite(path))?;
    }
    Ok(true)
}

/// Inserts a `github_mention_dedupe` receipt inside `tx` if the owning `todos`
/// row still exists (never gated on `todos.revision`).
pub(super) fn record_dedupe_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    receipt: &DedupeReceipt,
) -> Result<bool, WorkError> {
    if !todo_exists_in_tx(tx, path, &receipt.todo_id)? {
        return Ok(false);
    }
    tx.execute(
        "INSERT OR IGNORE INTO github_mention_dedupe
            (todo_id, kind, target_number, dedupe_key, recorded_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            receipt.todo_id,
            receipt.kind.as_str(),
            receipt.target_number,
            receipt.dedupe_key,
            receipt.now.to_string(),
        ],
    )
    .map_err(StateDbError::sqlite(path))?;
    Ok(true)
}

/// Upserts conditional surface validators inside `tx` when the owning `todos`
/// row still exists and has no open `withdrawal_intents` row. Clears cached
/// `etag` whenever `since_ts` advances past the stored value so the next
/// request with the newer `since` parameter never pairs it with an earlier
/// `ETag`.
pub(super) fn upsert_surface_validator_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    update: &SurfaceUpdate,
) -> Result<bool, WorkError> {
    if !todo_exists_in_tx(tx, path, &update.todo_id)?
        || has_withdrawal_intent_in_tx(tx, path, &update.todo_id)?
    {
        return Ok(false);
    }
    let prev: Option<(u64, Option<String>)> = tx
        .query_row(
            "SELECT target_number, since_ts FROM github_mention_surfaces
             WHERE todo_id = ?1 AND surface_kind = ?2",
            params![update.todo_id, update.surface_kind],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?;
    let prev_since = prev
        .and_then(|(target, since)| (target == update.target_number).then_some(since))
        .flatten();
    let since_advanced = match (&prev_since, update.validator.since_ts.as_deref()) {
        (None, Some(_)) => true,
        (Some(old), Some(new)) => new > old.as_str(),
        _ => false,
    };
    let stored_etag = if since_advanced {
        None
    } else {
        update.validator.etag.as_deref()
    };
    let stored_since = match (prev_since.as_deref(), update.validator.since_ts.as_deref()) {
        (Some(old), Some(new)) if old > new => Some(old),
        (_, Some(new)) => Some(new),
        (old, None) => old,
    };
    tx.execute(
        "INSERT INTO github_mention_surfaces
            (todo_id, surface_kind, target_number, etag, since_ts, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(todo_id, surface_kind) DO UPDATE SET
            target_number = excluded.target_number,
            etag = excluded.etag,
            since_ts = excluded.since_ts,
            updated_at = excluded.updated_at",
        params![
            update.todo_id,
            update.surface_kind,
            update.target_number,
            stored_etag,
            stored_since,
            update.now.to_string(),
        ],
    )
    .map_err(StateDbError::sqlite(path))?;
    Ok(true)
}

/// Clears cached per-surface `etag` values for `todo_id` inside an existing
/// `state/instrukt.db` transaction (`forget_etag`, `Work::reactivate`).
pub(super) fn clear_surface_etags_in_tx(
    conn: &Connection,
    path: &Path,
    todo_id: &str,
) -> Result<(), WorkError> {
    conn.execute(
        "UPDATE github_mention_surfaces SET etag = NULL WHERE todo_id = ?1",
        params![todo_id],
    )
    .map_err(StateDbError::sqlite(path))?;
    Ok(())
}

/// Prunes all four GitHub-mention bookkeeping tables for `todo_id` inside an
/// existing `state/instrukt.db` transaction (`complete_withdrawal`,
/// `Work::deliver`).
pub(super) fn prune_todo_mentions_in_tx(
    conn: &Connection,
    path: &Path,
    todo_id: &str,
) -> Result<(), WorkError> {
    for sql in [
        "DELETE FROM github_mention_surfaces WHERE todo_id = ?1",
        "DELETE FROM github_mentions_seen WHERE todo_id = ?1",
        "DELETE FROM github_mention_cursors WHERE todo_id = ?1",
        "DELETE FROM github_mention_dedupe WHERE todo_id = ?1",
    ] {
        conn.execute(sql, params![todo_id])
            .map_err(StateDbError::sqlite(path))?;
    }
    Ok(())
}

/// Short local `state/writer.lock` commit for Phase 1 post-effect receipts and
/// non-waking surface validators. Never writes `github_mention_cursors` and
/// never gates receipt persistence on `todos.revision`.
pub(super) fn commit_phase1_receipts(
    home: &Home,
    seen: &[SeenReceipt],
    dedupes: &[DedupeReceipt],
    surfaces: &[SurfaceUpdate],
) -> Result<(), WorkError> {
    if seen.is_empty() && dedupes.is_empty() && surfaces.is_empty() {
        return Ok(());
    }
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write(|tx| {
        for receipt in seen {
            record_seen_in_tx(tx, &path, receipt)?;
        }
        for receipt in dedupes {
            record_dedupe_in_tx(tx, &path, receipt)?;
        }
        for update in surfaces {
            upsert_surface_validator_in_tx(tx, &path, update)?;
        }
        Ok(())
    })
}

/// Short local `state/writer.lock` commit for Phase 2b `'screening_escalation'`
/// dedupe receipts. Never writes `github_mention_cursors` and never gates
/// receipt persistence on `todos.revision`.
pub(super) fn commit_dedupe_receipts(
    home: &Home,
    dedupes: &[DedupeReceipt],
) -> Result<(), WorkError> {
    if dedupes.is_empty() {
        return Ok(());
    }
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write(|tx| {
        for receipt in dedupes {
            record_dedupe_in_tx(tx, &path, receipt)?;
        }
        Ok(())
    })
}

/// Short local `state/writer.lock` commit called strictly after runner commits
/// `runtime_inputs` for waking mentions: records `github_mentions_seen`
/// (`outcome = 'handed_over'`), advances `github_mention_cursors`, and
/// advances completed waking `github_mention_surfaces` watermarks.
pub(super) fn confirm_handovers(
    home: &Home,
    handovers: &[HandoverConfirmation],
    surfaces: &[SurfaceUpdate],
) -> Result<(), WorkError> {
    if handovers.is_empty() && surfaces.is_empty() {
        return Ok(());
    }
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write(|tx| {
        for handover in handovers {
            let receipt = SeenReceipt {
                todo_id: handover.todo_id.clone(),
                comment_key: handover.comment_key.clone(),
                target_number: handover.target_number,
                thread_key: handover.thread_key.clone(),
                comment_created_at: handover.comment_created_at.clone(),
                outcome: MentionOutcome::HandedOver,
                now: handover.now,
            };
            record_seen_in_tx(tx, &path, &receipt)?;
            record_cursor_in_tx(tx, &path, handover)?;
        }
        for update in surfaces {
            upsert_surface_validator_in_tx(tx, &path, update)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::ids::ProjectSlug;
    use tempfile::TempDir;

    fn setup_home_with_todo(todo_id: &str, slug: &str) -> (TempDir, Home) {
        let dir = TempDir::new().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo").unwrap();
        let mut db = StateDb::open(&home).unwrap();
        db.write(|tx| {
            tx.execute(
                "INSERT INTO todos
                    (id, project, slug, kind, status, created_at, created_by, revision, sequence, catch_up)
                 VALUES (?1, ?2, ?3, 'feature', 'active', '2026-12-01T00:00:00Z', '{\"person\":\"tester\"}', 1, 0, 'skip')",
                params![todo_id, project.as_str(), slug],
            )
            .map_err(StateDbError::sqlite(&home.state_db_file()))?;
            Ok::<_, WorkError>(())
        })
        .unwrap();
        (dir, home)
    }

    #[test]
    fn dedupe_scopes_per_target_number_and_enforces_kind_check_constraint() {
        let (_dir, home) = setup_home_with_todo("t1", "alpha");
        let now: Timestamp = "2026-12-05T10:00:00Z".parse().unwrap();

        commit_phase1_receipts(
            &home,
            &[],
            &[DedupeReceipt {
                todo_id: "t1".into(),
                kind: DedupeKind::CollaboratorsOnly,
                target_number: 1,
                dedupe_key: "outsider".into(),
                now,
            }],
            &[],
        )
        .unwrap();

        assert!(dedupe_exists(&home, "t1", DedupeKind::CollaboratorsOnly, 1, "outsider").unwrap());
        assert!(!dedupe_exists(&home, "t1", DedupeKind::CollaboratorsOnly, 2, "outsider").unwrap());
        assert!(
            !dedupe_exists(&home, "t1", DedupeKind::ScreeningEscalation, 1, "outsider").unwrap()
        );

        let mut db = StateDb::open(&home).unwrap();
        let invalid = db.write(|tx| {
            tx.execute(
                "INSERT INTO github_mention_dedupe
                    (todo_id, kind, target_number, dedupe_key, recorded_at)
                 VALUES ('t1', 'invalid_kind', 1, 'x', '2026-12-05T10:00:00Z')",
                [],
            )
            .map_err(StateDbError::sqlite(&home.state_db_file()))?;
            Ok::<_, WorkError>(())
        });
        assert!(
            invalid.is_err(),
            "CHECK constraint must reject unknown github_mention_dedupe kinds"
        );
    }

    #[test]
    fn receipts_persist_across_concurrent_revision_advance_and_skip_deleted_todos() {
        let (_dir, home) = setup_home_with_todo("t1", "alpha");
        let now: Timestamp = "2026-12-05T10:00:00Z".parse().unwrap();

        // Simulate concurrent interactive `instrukt todo` write advancing `todos.revision`.
        let mut db = StateDb::open(&home).unwrap();
        db.write(|tx| {
            tx.execute(
                "UPDATE todos SET revision = revision + 5 WHERE id = 't1'",
                [],
            )
            .map_err(StateDbError::sqlite(&home.state_db_file()))?;
            Ok::<_, WorkError>(())
        })
        .unwrap();

        // Receipts for `t1` still commit despite the advanced revision, while receipts for
        // a deleted todo (`missing`) are skipped cleanly without FK errors.
        commit_dedupe_receipts(
            &home,
            &[
                DedupeReceipt {
                    todo_id: "t1".into(),
                    kind: DedupeKind::ScreeningEscalation,
                    target_number: 1,
                    dedupe_key: "issue-comment:77".into(),
                    now,
                },
                DedupeReceipt {
                    todo_id: "missing".into(),
                    kind: DedupeKind::ScreeningEscalation,
                    target_number: 9,
                    dedupe_key: "issue-comment:88".into(),
                    now,
                },
            ],
        )
        .unwrap();

        assert!(
            dedupe_exists(
                &home,
                "t1",
                DedupeKind::ScreeningEscalation,
                1,
                "issue-comment:77"
            )
            .unwrap()
        );
        assert!(
            !dedupe_exists(
                &home,
                "missing",
                DedupeKind::ScreeningEscalation,
                9,
                "issue-comment:88"
            )
            .unwrap()
        );
    }

    #[test]
    fn cursors_advance_only_on_confirm_handovers_and_etag_clears_on_since_advance() {
        let (_dir, home) = setup_home_with_todo("t1", "alpha");
        let now: Timestamp = "2026-12-05T10:00:00Z".parse().unwrap();

        commit_phase1_receipts(
            &home,
            &[SeenReceipt {
                todo_id: "t1".into(),
                comment_key: "issue-comment:10".into(),
                target_number: 1,
                thread_key: "issue:1".into(),
                comment_created_at: "2026-12-05T09:50:00Z".into(),
                outcome: MentionOutcome::FixedReply,
                now,
            }],
            &[],
            &[SurfaceUpdate {
                todo_id: "t1".into(),
                surface_kind: "issue_comments".into(),
                target_number: 1,
                validator: SurfaceValidator {
                    etag: Some("\"etag-1\"".into()),
                    since_ts: Some("2026-12-05T09:50:00Z".into()),
                },
                now,
            }],
        )
        .unwrap();

        assert_eq!(
            thread_cursor(&home, "t1", "issue:1").unwrap(),
            None,
            "Phase 1 non-waking receipts must never advance github_mention_cursors"
        );
        assert!(
            all_seen_keys(&home, "t1")
                .unwrap()
                .contains("issue-comment:10")
        );
        assert!(!is_handed_over(&home, "t1", "issue-comment:10").unwrap());
        assert_eq!(
            surface_validator(&home, "t1", "issue_comments", 1).unwrap(),
            Some(SurfaceValidator {
                etag: None,
                since_ts: Some("2026-12-05T09:50:00Z".into()),
            }),
            "advancing since_ts from None clears cached etag"
        );

        // Same since_ts keeps etag; strictly newer since_ts clears etag.
        commit_phase1_receipts(
            &home,
            &[],
            &[],
            &[SurfaceUpdate {
                todo_id: "t1".into(),
                surface_kind: "issue_comments".into(),
                target_number: 1,
                validator: SurfaceValidator {
                    etag: Some("\"etag-2\"".into()),
                    since_ts: Some("2026-12-05T09:50:00Z".into()),
                },
                now,
            }],
        )
        .unwrap();
        assert_eq!(
            surface_validator(&home, "t1", "issue_comments", 1).unwrap(),
            Some(SurfaceValidator {
                etag: Some("\"etag-2\"".into()),
                since_ts: Some("2026-12-05T09:50:00Z".into()),
            })
        );

        confirm_handovers(
            &home,
            &[HandoverConfirmation {
                todo_id: "t1".into(),
                comment_key: "issue-comment:20".into(),
                target_number: 1,
                thread_key: "issue:1".into(),
                comment_created_at: "2026-12-05T09:55:00Z".into(),
                now,
            }],
            &[SurfaceUpdate {
                todo_id: "t1".into(),
                surface_kind: "issue_comments".into(),
                target_number: 1,
                validator: SurfaceValidator {
                    etag: Some("\"etag-3\"".into()),
                    since_ts: Some("2026-12-05T09:55:00Z".into()),
                },
                now,
            }],
        )
        .unwrap();

        assert!(is_handed_over(&home, "t1", "issue-comment:20").unwrap());
        assert_eq!(
            thread_cursor(&home, "t1", "issue:1").unwrap(),
            Some(ThreadCursor {
                last_comment_key: "issue-comment:20".into(),
                last_comment_at: "2026-12-05T09:55:00Z".into(),
            })
        );
        assert_eq!(
            surface_validator(&home, "t1", "issue_comments", 1).unwrap(),
            Some(SurfaceValidator {
                etag: None,
                since_ts: Some("2026-12-05T09:55:00Z".into()),
            })
        );
    }
}
