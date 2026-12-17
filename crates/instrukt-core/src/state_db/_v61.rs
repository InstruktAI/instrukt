//! Schema version 61 migration: outside-contribution settlement and observation
//! tables, `read_heads` constraint rebuild for `contribution`, `session_bindings`
//! placement resolution backfill, and `RuntimeStart` `worktree.resolution`
//! conversion across all six persisted request tables
//! (`project/instrukt/spec/feature/work/state-database`).

use rusqlite::params;
use serde_json::Value;

const REQUEST_TABLES: [&str; 6] = [
    "runtime_bindings",
    "runtime_generations",
    "procedure_responsibilities",
    "procedure_generations",
    "manual_standing_reservations",
    "connected_conversations",
];

fn abort(message: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),
        Some(message.into()),
    )
}

fn valid_resolution(value: &str) -> bool {
    matches!(value, "unspecified" | "local_commit")
}

/// Applies schema version 61 inside the migration transaction:
/// 1. Work-owned `contribution_settlements` and `contribution_action_cursors`.
/// 2. Runner-owned `read_heads` rebuild (`contribution`) and `contribution_observations`.
/// 3. Work `session_bindings` evidence conversion for `placement_resolution`.
/// 4. Runtime `request` JSON conversion for `worktree.resolution` across all six tables.
pub(super) fn migrate(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE contribution_settlements (
             project              TEXT NOT NULL,
             repository           TEXT NOT NULL,
             pull_request         INTEGER NOT NULL CHECK (pull_request > 0),
             decision             TEXT NOT NULL CHECK (decision IN ('adopt', 'decline')),
             offer_id             TEXT NOT NULL,
             comparison_digest    TEXT NOT NULL,
             head_sha             TEXT NOT NULL,
             comparison_base_sha  TEXT NOT NULL,
             target_branch        TEXT NOT NULL,
             source_url           TEXT NOT NULL,
             contributor_login    TEXT NOT NULL,
             owner_actor          TEXT NOT NULL,
             decision_comment_key TEXT NOT NULL,
             decision_comment_url TEXT,
             decision_writers     TEXT NOT NULL,
             decided_at           TEXT NOT NULL,
             todo_id              TEXT,
             input_digest         TEXT,
             pin_ref              TEXT,
             pin_released_at      TEXT,
             disposition_state    TEXT NOT NULL DEFAULT 'pending'
                                  CHECK (disposition_state IN ('pending', 'noticed', 'closed', 'delivered')),
             notice_comment_id    INTEGER,
             notice_comment_url   TEXT,
             delivery_commit      TEXT,
             delivery_comment_id  INTEGER,
             closed_at            TEXT,
             updated_at           TEXT NOT NULL,
             PRIMARY KEY (project, repository, pull_request),
             CHECK ((decision = 'adopt' AND todo_id IS NOT NULL) OR (decision = 'decline' AND todo_id IS NULL))
         );
         CREATE UNIQUE INDEX contribution_settlements_todo
             ON contribution_settlements (todo_id)
             WHERE todo_id IS NOT NULL;
         CREATE INDEX contribution_settlements_outstanding
             ON contribution_settlements (project, disposition_state)
             WHERE disposition_state NOT IN ('closed', 'delivered');
         CREATE TABLE contribution_action_cursors (
             project          TEXT NOT NULL,
             repository       TEXT NOT NULL,
             pull_request     INTEGER NOT NULL CHECK (pull_request > 0),
             last_comment_key TEXT NOT NULL,
             last_comment_at  TEXT NOT NULL,
             PRIMARY KEY (project, repository, pull_request)
         );
         CREATE TABLE read_heads_v61 (
             project      TEXT NOT NULL,
             subject_kind TEXT NOT NULL CHECK (subject_kind IN ('candidate', 'canonical', 'dependency', 'proposal', 'contribution')),
             subject_key  TEXT NOT NULL,
             head         TEXT NOT NULL,
             observed_at  TEXT NOT NULL,
             PRIMARY KEY (project, subject_kind, subject_key)
         );
         INSERT INTO read_heads_v61 (project, subject_kind, subject_key, head, observed_at)
         SELECT project, subject_kind, subject_key, head, observed_at
         FROM read_heads;
         DROP TABLE read_heads;
         ALTER TABLE read_heads_v61 RENAME TO read_heads;
         CREATE TABLE contribution_observations (
             project             TEXT NOT NULL,
             repository          TEXT NOT NULL,
             pull_request        INTEGER NOT NULL CHECK (pull_request > 0),
             comparison_digest   TEXT NOT NULL,
             head_sha            TEXT NOT NULL,
             comparison_base_sha TEXT NOT NULL,
             target_branch       TEXT NOT NULL,
             source_url          TEXT NOT NULL,
             contributor_login   TEXT NOT NULL,
             bar_passed          INTEGER NOT NULL CHECK (bar_passed IN (0, 1)),
             check_run_id        INTEGER,
             offer_id            TEXT,
             offer_comment_id    INTEGER,
             offer_comment_key   TEXT,
             offer_comment_url   TEXT,
             offer_published_at  TEXT,
             updated_at          TEXT NOT NULL,
             PRIMARY KEY (project, repository, pull_request)
         );
         CREATE INDEX contribution_observations_head
             ON contribution_observations (project, repository, head_sha);",
    )?;
    migrate_session_bindings(tx)?;
    migrate_runtime_requests(tx)?;
    Ok(())
}

fn migrate_session_bindings(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare("SELECT rowid, evidence FROM session_bindings ORDER BY rowid")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut update = tx.prepare("UPDATE session_bindings SET evidence = ?1 WHERE rowid = ?2")?;
    for (rowid, raw) in rows {
        let mut value: Value = serde_json::from_str(&raw).map_err(|err| {
            abort(format!(
                "v61 migration: session_bindings rowid {rowid} holds invalid JSON: {err}"
            ))
        })?;
        let Some(obj) = value.as_object_mut() else {
            return Err(abort(format!(
                "v61 migration: session_bindings rowid {rowid} evidence is not a JSON object"
            )));
        };
        if let Some(existing) = obj.get("placement_resolution") {
            match existing {
                Value::Null => {}
                Value::String(text) if valid_resolution(text) => {}
                _ => {
                    return Err(abort(format!(
                        "v61 migration: session_bindings rowid {rowid} holds invalid placement_resolution"
                    )));
                }
            }
            continue;
        }
        let has_placement = obj.get("start_from").is_some_and(|v| !v.is_null())
            || obj.get("branch").is_some_and(|v| !v.is_null());
        let resolution_value = if has_placement {
            Value::String("unspecified".into())
        } else {
            Value::Null
        };
        obj.insert("placement_resolution".into(), resolution_value);
        let encoded = serde_json::to_string(&value).map_err(|err| {
            abort(format!(
                "v61 migration: cannot serialize session_bindings rowid {rowid}: {err}"
            ))
        })?;
        update.execute(params![encoded, rowid])?;
    }
    Ok(())
}

fn migrate_runtime_requests(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    for table in REQUEST_TABLES {
        let rows: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT rowid, request FROM {table} WHERE request IS NOT NULL ORDER BY rowid"
            ))?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut update =
            tx.prepare(&format!("UPDATE {table} SET request = ?1 WHERE rowid = ?2"))?;
        for (rowid, raw) in rows {
            let mut value: Value = serde_json::from_str(&raw).map_err(|err| {
                abort(format!(
                    "v61 migration: {table} rowid {rowid} holds invalid request JSON: {err}"
                ))
            })?;
            let Some(obj) = value.as_object_mut() else {
                return Err(abort(format!(
                    "v61 migration: {table} rowid {rowid} request is not a JSON object"
                )));
            };
            let Some(worktree) = obj.get_mut("worktree") else {
                continue;
            };
            if worktree.is_null() {
                continue;
            }
            let Some(wt_obj) = worktree.as_object_mut() else {
                return Err(abort(format!(
                    "v61 migration: {table} rowid {rowid} request.worktree is neither null nor an object"
                )));
            };
            for required in ["from", "base", "branch"] {
                if !wt_obj.get(required).is_some_and(Value::is_string) {
                    return Err(abort(format!(
                        "v61 migration: {table} rowid {rowid} request.worktree.{required} is missing or not a string"
                    )));
                }
            }
            let changed = match wt_obj.get("resolution") {
                None => {
                    wt_obj.insert("resolution".into(), Value::String("unspecified".into()));
                    true
                }
                Some(Value::String(text)) if valid_resolution(text) => {
                    if text == "local_commit" {
                        let base = wt_obj.get("base").and_then(Value::as_str).unwrap_or("");
                        let from = wt_obj.get("from").and_then(Value::as_str).unwrap_or("");
                        if crate::ids::CommitSha::parse(base).is_err() || from != base {
                            return Err(abort(format!(
                                "v61 migration: {table} rowid {rowid} local_commit worktree requires full commit SHA in from and base"
                            )));
                        }
                    }
                    false
                }
                Some(_) => {
                    return Err(abort(format!(
                        "v61 migration: {table} rowid {rowid} request.worktree.resolution is invalid"
                    )));
                }
            };
            if changed {
                let encoded = serde_json::to_string(&value).map_err(|err| {
                    abort(format!(
                        "v61 migration: cannot serialize {table} rowid {rowid} request: {err}"
                    ))
                })?;
                update.execute(params![encoded, rowid])?;
            }
        }
    }
    Ok(())
}
