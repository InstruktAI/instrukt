//! Compact GitHub-mention cursor storage in `state/instrukt.db` v63
//! (`github_surface_cursors`, under the disjoint `mention:<todo_id>:` scope
//! namespace) plus thin delegation to Runner's published [`RequestValidators`]
//! contract for conditional ETags (`surface:mention:…`).
//!
//! All reads execute lock-free via WAL snapshot (`StateRead`); all writes
//! execute in short local transactions under `state/writer.lock` that never
//! span GitHub REST/GraphQL or LLM screening network I/O (Issue #106).

use std::cmp::Ordering;
use std::path::Path;

use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, Transaction, params};
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use instrukt_runner::state::{RunnerState, StateError};
use instrukt_runner::validators::{
    RequestValidators, surface_mention_key, surface_mention_surface_prefix,
    surface_mention_todo_prefix,
};

use super::_error::WorkError;
pub(crate) use super::_github_surfaces::compare_cursor_tuple;

/// One persisted mention cursor row from `github_surface_cursors`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionCursor {
    pub target_number: u64,
    pub last_comment_key: String,
    pub last_comment_at: String,
}

/// Requested monotonic cursor update inside a short local transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CursorAdvance {
    pub todo_id: String,
    pub scope_key: String,
    pub target_number: u64,
    pub last_comment_key: String,
    pub last_comment_at: String,
}

/// Requested conditional ETag mutation in Runner's `request_validators` home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ValidatorOp {
    pub todo_id: String,
    pub key: String,
    /// When `target_number` changed on a surface, prune older keys under this
    /// prefix (`surface:mention:<todo_id>:<surface_kind>:`) before updating.
    pub stale_prefix: Option<String>,
    /// `Some(etag)` upserts guarded on live todo existence + no open
    /// `withdrawal_intents`; `None` deletes the key.
    pub put_etag: Option<String>,
}

/// Disjoint `scope_key` for per-surface monotonic polling watermarks.
pub(super) fn surface_scope_key(todo_id: &str, surface_kind: &str) -> String {
    format!("mention:{todo_id}:surface:{surface_kind}")
}

/// Disjoint `scope_key` for per-thread waking context boundaries (`SC-10`).
pub(super) fn thread_scope_key(todo_id: &str, thread_key: &str) -> String {
    format!("mention:{todo_id}:thread:{thread_key}")
}

/// Prefix matching all `github_surface_cursors` scopes of one `todo_id`.
pub(super) fn todo_scope_prefix(todo_id: &str) -> String {
    format!("mention:{todo_id}:")
}

/// Validator key inside Runner's `request_validators` table.
pub(super) fn mention_validator_key(
    todo_id: &str,
    surface_kind: &str,
    target_number: u64,
) -> String {
    surface_mention_key(todo_id, surface_kind, target_number)
}

/// Prefix matching all validators of one `(todo_id, surface_kind)` across
/// target numbers (for target-number change reset).
pub(super) fn mention_surface_prefix(todo_id: &str, surface_kind: &str) -> String {
    surface_mention_surface_prefix(todo_id, surface_kind)
}

/// Prefix matching all validators of one `todo_id` (for `forget_etag`,
/// `reactivate`, `complete_withdrawal`, `deliver`, and `delete_if`).
pub(super) fn mention_todo_prefix(todo_id: &str) -> String {
    surface_mention_todo_prefix(todo_id)
}

fn map_runner_state_error(err: StateError) -> WorkError {
    match err {
        StateError::Db(db) => WorkError::StateDb(db),
        StateError::Fs(fs) => WorkError::Fs(fs),
        StateError::Symlink { path } => WorkError::Symlink { path },
        StateError::Read { path, source } => WorkError::Io { path, source },
        StateError::InvalidFile { path, message } => {
            WorkError::StateDb(StateDbError::invalid(&path, message))
        }
    }
}

/// Lock-free WAL lookup of one mention row from `github_surface_cursors`.
pub(super) fn load_cursor(
    home: &Home,
    project: &ProjectSlug,
    scope_key: &str,
) -> Result<Option<MentionCursor>, WorkError> {
    let Some(db) = StateRead::open(home)? else {
        return Ok(None);
    };
    let row: Option<(u64, String, String)> = db
        .conn()
        .query_row(
            "SELECT number, last_comment_key, last_comment_at
             FROM github_surface_cursors
             WHERE project = ?1 AND scope_key = ?2",
            params![project.as_str(), scope_key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(StateDbError::sqlite(db.path()))?;
    Ok(row.map(
        |(target_number, last_comment_key, last_comment_at)| MentionCursor {
            target_number,
            last_comment_key,
            last_comment_at,
        },
    ))
}

/// Lock-free WAL lookup of a surface's cached ETag in Runner's
/// `request_validators` home.
pub(super) fn get_surface_etag(
    home: &Home,
    project: &ProjectSlug,
    key: &str,
) -> Result<Option<String>, WorkError> {
    RequestValidators::new(RunnerState::new(home))
        .get_etag(project, key)
        .map_err(map_runner_state_error)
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

fn todo_exists_in_tx(tx: &Transaction<'_>, path: &Path, todo_id: &str) -> Result<bool, WorkError> {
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

/// Advances one mention `github_surface_cursors` row monotonically inside `tx`
/// if the owning `todos` row still exists (never gated on `todos.revision`).
/// Replaces stale target rows immediately if `target_number` changed; otherwise
/// advances only when `(last_comment_at, last_comment_key)` is strictly greater
/// than stored.
pub(super) fn advance_cursor_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    project: &ProjectSlug,
    advance: &CursorAdvance,
) -> Result<bool, WorkError> {
    if !todo_exists_in_tx(tx, path, &advance.todo_id)? {
        return Ok(false);
    }
    let existing: Option<(u64, String, String)> = tx
        .query_row(
            "SELECT number, last_comment_key, last_comment_at
             FROM github_surface_cursors
             WHERE project = ?1 AND scope_key = ?2",
            params![project.as_str(), advance.scope_key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?;
    let target_changed = existing
        .as_ref()
        .is_some_and(|(old_target, _, _)| *old_target != advance.target_number);
    let should_write = match existing {
        None => true,
        Some(_) if target_changed => true,
        Some((_, old_key, old_at)) => {
            compare_cursor_tuple(
                &advance.last_comment_at,
                &advance.last_comment_key,
                &old_at,
                &old_key,
            ) == Ordering::Greater
        }
    };
    if should_write {
        if target_changed {
            tx.execute(
                "DELETE FROM github_surface_cursors
                 WHERE project = ?1 AND scope_key = ?2 AND number != ?3",
                params![project.as_str(), advance.scope_key, advance.target_number],
            )
            .map_err(StateDbError::sqlite(path))?;
        }
        tx.execute(
            "INSERT INTO github_surface_cursors
                (project, number, scope_key, last_comment_key, last_comment_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (project, number, scope_key) DO UPDATE SET
                last_comment_key = excluded.last_comment_key,
                last_comment_at = excluded.last_comment_at",
            params![
                project.as_str(),
                advance.target_number,
                advance.scope_key,
                advance.last_comment_key,
                advance.last_comment_at,
            ],
        )
        .map_err(StateDbError::sqlite(path))?;
    }
    Ok(true)
}

fn apply_validator_op_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    project: &ProjectSlug,
    op: &ValidatorOp,
) -> Result<(), WorkError> {
    if let Some(prefix) = &op.stale_prefix {
        RequestValidators::delete_prefix_in_tx(tx, project, prefix)
            .map_err(map_runner_state_error)?;
    }
    match &op.put_etag {
        Some(etag)
            if todo_exists_in_tx(tx, path, &op.todo_id)?
                && !has_withdrawal_intent_in_tx(tx, path, &op.todo_id)? =>
        {
            RequestValidators::put_etag_in_tx(tx, project, &op.key, etag)
                .map_err(map_runner_state_error)?;
        }
        _ => {
            RequestValidators::delete_in_tx(tx, project, &op.key)
                .map_err(map_runner_state_error)?;
        }
    }
    Ok(())
}

/// Short local `state/writer.lock` commit applying cursor advances and
/// conditional validator updates atomically.
pub(super) fn commit_cursors_and_validators(
    home: &Home,
    project: &ProjectSlug,
    cursors: &[CursorAdvance],
    validators: &[ValidatorOp],
) -> Result<(), WorkError> {
    if cursors.is_empty() && validators.is_empty() {
        return Ok(());
    }
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write(|tx| {
        for advance in cursors {
            advance_cursor_in_tx(tx, &path, project, advance)?;
        }
        for op in validators {
            apply_validator_op_in_tx(tx, &path, project, op)?;
        }
        Ok(())
    })
}

/// Clears cached per-surface ETags for `todo_id` in Runner's
/// `request_validators` home inside an active `state/instrukt.db` transaction
/// (`forget_etag`, `Work::reactivate`), preserving `github_surface_cursors`.
pub(super) fn clear_surface_etags_in_tx(
    tx: &Transaction<'_>,
    project: &ProjectSlug,
    todo_id: &str,
) -> Result<(), WorkError> {
    RequestValidators::delete_prefix_in_tx(tx, project, &mention_todo_prefix(todo_id))
        .map_err(map_runner_state_error)
}

/// Prunes both `github_surface_cursors` (`mention:<todo_id>:…`) and
/// `request_validators` (`surface:mention:<todo_id>:…`) for `todo_id` inside
/// an active `state/instrukt.db` transaction (`Store::delete_if`,
/// `Store::complete_withdrawal`, `Store::complete_qualifying_holders`,
/// `Work::deliver`).
pub(super) fn prune_todo_mentions_in_tx(
    tx: &Transaction<'_>,
    path: &Path,
    project: &ProjectSlug,
    todo_id: &str,
) -> Result<(), WorkError> {
    let prefix = todo_scope_prefix(todo_id);
    tx.execute(
        "DELETE FROM github_surface_cursors
         WHERE project = ?1 AND substr(scope_key, 1, length(?2)) = ?2",
        params![project.as_str(), prefix],
    )
    .map_err(StateDbError::sqlite(path))?;
    clear_surface_etags_in_tx(tx, project, todo_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_home_with_todo(todo_id: &str, slug: &str) -> (tempfile::TempDir, Home, ProjectSlug) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo").unwrap();
        let mut db = StateDb::open(&home).unwrap();
        let db_path = home.state_db_file();
        db.write(|tx| {
            tx.execute(
                "INSERT INTO todos
                    (id, project, slug, kind, status, created_at, created_by, revision, sequence, catch_up)
                 VALUES (?1, ?2, ?3, 'feature', 'active', '2026-12-01T00:00:00Z', '{\"person\":\"tester\"}', 1, 0, 'skip')",
                params![todo_id, project.as_str(), slug],
            )
            .map_err(StateDbError::sqlite(&db_path))?;
            Ok::<_, WorkError>(())
        })
        .unwrap();
        (dir, home, project)
    }

    #[test]
    fn cursor_comparison_uses_numeric_comment_id_and_overwrites_on_target_number_change() {
        let (_dir, home, project) = setup_home_with_todo("t1", "alpha");
        let scope = surface_scope_key("t1", "issue_comments");

        // Same timestamp: numeric ID 10 > 9 (lexicographic `"10" < "9"` must NOT regress).
        assert_eq!(
            compare_cursor_tuple(
                "2026-12-05T10:00:00Z",
                "issue-comment:10",
                "2026-12-05T10:00:00+00:00",
                "issue-comment:9",
            ),
            Ordering::Greater
        );

        commit_cursors_and_validators(
            &home,
            &project,
            &[CursorAdvance {
                todo_id: "t1".into(),
                scope_key: scope.clone(),
                target_number: 7,
                last_comment_key: "issue-comment:9".into(),
                last_comment_at: "2026-12-05T10:00:00Z".into(),
            }],
            &[],
        )
        .unwrap();

        // Advance at same timestamp from 9 -> 10.
        commit_cursors_and_validators(
            &home,
            &project,
            &[CursorAdvance {
                todo_id: "t1".into(),
                scope_key: scope.clone(),
                target_number: 7,
                last_comment_key: "issue-comment:10".into(),
                last_comment_at: "2026-12-05T10:00:00Z".into(),
            }],
            &[],
        )
        .unwrap();
        assert_eq!(
            load_cursor(&home, &project, &scope).unwrap(),
            Some(MentionCursor {
                target_number: 7,
                last_comment_key: "issue-comment:10".into(),
                last_comment_at: "2026-12-05T10:00:00Z".into(),
            })
        );

        // Regressing cursor for same target_number is ignored.
        commit_cursors_and_validators(
            &home,
            &project,
            &[CursorAdvance {
                todo_id: "t1".into(),
                scope_key: scope.clone(),
                target_number: 7,
                last_comment_key: "issue-comment:9".into(),
                last_comment_at: "2026-12-05T10:00:00Z".into(),
            }],
            &[],
        )
        .unwrap();
        assert_eq!(
            load_cursor(&home, &project, &scope)
                .unwrap()
                .unwrap()
                .last_comment_key,
            "issue-comment:10"
        );

        // New target_number (e.g., new PR #8) replaces the stale PR #7 cursor.
        commit_cursors_and_validators(
            &home,
            &project,
            &[CursorAdvance {
                todo_id: "t1".into(),
                scope_key: scope.clone(),
                target_number: 8,
                last_comment_key: "issue-comment:1".into(),
                last_comment_at: "2026-12-05T09:00:00Z".into(),
            }],
            &[],
        )
        .unwrap();
        assert_eq!(
            load_cursor(&home, &project, &scope).unwrap(),
            Some(MentionCursor {
                target_number: 8,
                last_comment_key: "issue-comment:1".into(),
                last_comment_at: "2026-12-05T09:00:00Z".into(),
            })
        );
    }

    #[test]
    fn cursors_survive_concurrent_revision_advance_and_withdrawal_blocks_etag_writes() {
        let (_dir, home, project) = setup_home_with_todo("t1", "alpha");
        let scope = surface_scope_key("t1", "issue_comments");
        let deleted_scope = surface_scope_key("deleted-todo", "issue_comments");
        let vkey = mention_validator_key("t1", "issue_comments", 7);

        // Advance `todos.revision` concurrently; cursor still commits and deleted todo is skipped.
        let mut db = StateDb::open(&home).unwrap();
        let db_path = home.state_db_file();
        db.write(|tx| {
            tx.execute(
                "UPDATE todos SET revision = revision + 5 WHERE id = 't1'",
                [],
            )
            .map_err(StateDbError::sqlite(&db_path))?;
            Ok::<_, WorkError>(())
        })
        .unwrap();

        commit_cursors_and_validators(
            &home,
            &project,
            &[
                CursorAdvance {
                    todo_id: "t1".into(),
                    scope_key: scope.clone(),
                    target_number: 7,
                    last_comment_key: "issue-comment:1".into(),
                    last_comment_at: "2026-12-05T10:00:00Z".into(),
                },
                CursorAdvance {
                    todo_id: "deleted-todo".into(),
                    scope_key: deleted_scope.clone(),
                    target_number: 7,
                    last_comment_key: "issue-comment:2".into(),
                    last_comment_at: "2026-12-05T10:00:00Z".into(),
                },
            ],
            &[ValidatorOp {
                todo_id: "t1".into(),
                key: vkey.clone(),
                stale_prefix: None,
                put_etag: Some("\"e1\"".into()),
            }],
        )
        .unwrap();
        assert!(load_cursor(&home, &project, &scope).unwrap().is_some());
        assert!(
            load_cursor(&home, &project, &deleted_scope)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            get_surface_etag(&home, &project, &vkey).unwrap().as_deref(),
            Some("\"e1\"")
        );

        // Open withdrawal intent suppresses put_etag and clears existing validator.
        db.write(|tx| {
            tx.execute(
                "INSERT INTO withdrawal_intents
                    (todo_id, branch, branch_head, worktrees, workspace_path, workspace, branch_state, started_at)
                 VALUES ('t1', NULL, NULL, '[]', '/tmp/ws', 'absent', 'pending', '2026-12-05T10:00:00Z')",
                [],
            )
            .map_err(StateDbError::sqlite(&db_path))?;
            Ok::<_, WorkError>(())
        })
        .unwrap();
        commit_cursors_and_validators(
            &home,
            &project,
            &[],
            &[ValidatorOp {
                todo_id: "t1".into(),
                key: vkey.clone(),
                stale_prefix: None,
                put_etag: Some("\"e2\"".into()),
            }],
        )
        .unwrap();
        assert_eq!(
            get_surface_etag(&home, &project, &vkey).unwrap(),
            None,
            "open withdrawal intent must prevent persisting a cached ETag"
        );
    }
}
