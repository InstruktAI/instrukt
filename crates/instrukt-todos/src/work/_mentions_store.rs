//! Write-isolated SQLite store for GitHub mention observation bookkeeping
//! (`state/github-mentions.db` under `state/github-mentions.lock`, baseline
//! schema v1).
//!
//! Owned by the `work` bounded context; never acquires `state/writer.lock`.
//! Read-only callers use lock-free WAL snapshots and return empty state when
//! the database does not yet exist on disk.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{self, OptionalExtension as _, params};
use instrukt_core::state_db::{Schema, StateDbError, Store, StoreDb, StoreError, StoreLock};
use jiff::Timestamp;

use super::_error::WorkError;

const NAME: &str = "the GitHub mention observation store";
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: include_str!("mentions-schema-v1.sql"),
    migrations: &[],
};

/// Store descriptor for `state/github-mentions.db` under
/// `state/github-mentions.lock`, registered with runner's upgrade boundary.
pub fn store(home: &Home) -> Store {
    Store {
        name: NAME,
        file: home.github_mentions_db_file(),
        lock: StoreLock::Exclusive(home.github_mentions_lock_file(), LOCK_TIMEOUT),
        schema: SCHEMA,
    }
}

/// Primary key of an observed GitHub comment/review surface for one todo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceKey<'a> {
    pub project: &'a str,
    pub todo_id: &'a str,
    pub surface_kind: &'a str,
    pub target_number: u64,
}

/// Conditional HTTP validators persisted per observed GitHub comment/review
/// surface (`issue_comments`, `pr_issue_comments`, `pr_reviews`,
/// `pr_review_comments`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SurfaceValidator {
    pub etag: Option<String>,
    pub since_ts: Option<String>,
}

/// Recorded disposition of an observed GitHub comment/review mention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MentionOutcome {
    HandedOver,
    FixedReply,
    CollaboratorsOnly,
    IgnoredBot,
}

impl MentionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HandedOver => "handed_over",
            Self::FixedReply => "fixed_reply",
            Self::CollaboratorsOnly => "collaborators_only",
            Self::IgnoredBot => "ignored_bot",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "handed_over" => Some(Self::HandedOver),
            "fixed_reply" => Some(Self::FixedReply),
            "collaborators_only" => Some(Self::CollaboratorsOnly),
            "ignored_bot" => Some(Self::IgnoredBot),
            _ => None,
        }
    }
}

/// Input parameters for recording a seen mention outcome or handover.
#[derive(Debug, Clone, Copy)]
pub struct SeenReceipt<'a> {
    pub project: &'a str,
    pub todo_id: &'a str,
    pub comment_key: &'a str,
    pub target_number: u64,
    pub thread_key: &'a str,
    pub comment_created_at: &'a str,
    pub now: Timestamp,
}

/// One seen mention receipt in `github_mentions_seen`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenMention {
    pub comment_key: String,
    pub target_number: u64,
    pub thread_key: String,
    pub outcome: MentionOutcome,
    pub comment_created_at: String,
    pub recorded_at: String,
}

/// Per-thread context cursor tracking the last mention handed over to the
/// orchestrator on a thread (`issue:<n>`, `pr:<n>`, `pr-thread:<n>:<root>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadCursor {
    pub last_comment_key: String,
    pub last_comment_at: String,
}

/// Handle over `state/github-mentions.db`.
#[derive(Debug, Clone)]
pub struct MentionsStore {
    home: Home,
}

impl MentionsStore {
    pub fn new(home: Home) -> Self {
        Self { home }
    }

    /// Lock-free WAL snapshot read of a surface's stored `ETag` and `since`
    /// timestamp; returns `None` when absent or when the DB has not been
    /// created yet.
    pub fn surface_validator(
        &self,
        key: SurfaceKey<'_>,
    ) -> Result<Option<SurfaceValidator>, WorkError> {
        let descriptor = store(&self.home);
        let path = descriptor.file.clone();
        let Some(conn) = descriptor
            .read(self.home.opening().store_access())
            .map_err(store_err)?
        else {
            return Ok(None);
        };
        conn.query_row(
            "SELECT etag, since_ts FROM github_mention_surfaces
             WHERE project = ?1 AND todo_id = ?2 AND surface_kind = ?3 AND target_number = ?4",
            params![
                key.project,
                key.todo_id,
                key.surface_kind,
                key.target_number
            ],
            |row| {
                Ok(SurfaceValidator {
                    etag: row.get(0)?,
                    since_ts: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(sqlite_err(&path))
    }

    /// Lock-free WAL snapshot read of a single seen mention receipt.
    pub fn seen_mention(
        &self,
        project: &str,
        todo_id: &str,
        comment_key: &str,
    ) -> Result<Option<SeenMention>, WorkError> {
        let descriptor = store(&self.home);
        let path = descriptor.file.clone();
        let Some(conn) = descriptor
            .read(self.home.opening().store_access())
            .map_err(store_err)?
        else {
            return Ok(None);
        };
        let row: Option<(String, u64, String, String, String, String)> = conn
            .query_row(
                "SELECT comment_key, target_number, thread_key, outcome, comment_created_at, recorded_at
                 FROM github_mentions_seen
                 WHERE project = ?1 AND todo_id = ?2 AND comment_key = ?3",
                params![project, todo_id, comment_key],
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
            .map_err(sqlite_err(&path))?;
        let Some((
            comment_key,
            target_number,
            thread_key,
            outcome_raw,
            comment_created_at,
            recorded_at,
        )) = row
        else {
            return Ok(None);
        };
        let outcome = MentionOutcome::parse(&outcome_raw).ok_or_else(|| {
            WorkError::StateDb(StateDbError::invalid(
                &path,
                format!("unknown github_mentions_seen outcome `{outcome_raw}`"),
            ))
        })?;
        Ok(Some(SeenMention {
            comment_key,
            target_number,
            thread_key,
            outcome,
            comment_created_at,
            recorded_at,
        }))
    }

    /// Lock-free check whether `comment_key` was previously handed over to the
    /// orchestrator for `(project, todo_id)`.
    pub fn is_handed_over(
        &self,
        project: &str,
        todo_id: &str,
        comment_key: &str,
    ) -> Result<bool, WorkError> {
        Ok(self
            .seen_mention(project, todo_id, comment_key)?
            .is_some_and(|seen| seen.outcome == MentionOutcome::HandedOver))
    }

    /// Lock-free set of all seen comment keys for `(project, todo_id)`.
    pub fn all_seen_keys(
        &self,
        project: &str,
        todo_id: &str,
    ) -> Result<BTreeSet<String>, WorkError> {
        let descriptor = store(&self.home);
        let path = descriptor.file.clone();
        let Some(conn) = descriptor
            .read(self.home.opening().store_access())
            .map_err(store_err)?
        else {
            return Ok(BTreeSet::new());
        };
        let mut stmt = conn
            .prepare(
                "SELECT comment_key FROM github_mentions_seen
                 WHERE project = ?1 AND todo_id = ?2",
            )
            .map_err(sqlite_err(&path))?;
        let rows = stmt
            .query_map(params![project, todo_id], |row| row.get::<_, String>(0))
            .map_err(sqlite_err(&path))?
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(sqlite_err(&path))?;
        Ok(rows)
    }

    /// Lock-free read of the per-thread context cursor.
    pub fn thread_cursor(
        &self,
        project: &str,
        todo_id: &str,
        thread_key: &str,
    ) -> Result<Option<ThreadCursor>, WorkError> {
        let descriptor = store(&self.home);
        let path = descriptor.file.clone();
        let Some(conn) = descriptor
            .read(self.home.opening().store_access())
            .map_err(store_err)?
        else {
            return Ok(None);
        };
        conn.query_row(
            "SELECT last_comment_key, last_comment_at FROM github_mention_cursors
             WHERE project = ?1 AND todo_id = ?2 AND thread_key = ?3",
            params![project, todo_id, thread_key],
            |row| {
                Ok(ThreadCursor {
                    last_comment_key: row.get(0)?,
                    last_comment_at: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(sqlite_err(&path))
    }

    /// Atomically records a `handed_over` mention receipt and advances the
    /// thread's context cursor under `state/github-mentions.lock`.
    pub fn record_handed_over_and_cursor(&self, receipt: SeenReceipt<'_>) -> Result<(), WorkError> {
        let mut db = StoreDb::open(&store(&self.home)).map_err(store_err)?;
        let path = db.path().to_path_buf();
        let now_str = receipt.now.to_string();
        db.write(|tx| {
            tx.execute(
                "INSERT INTO github_mentions_seen
                    (project, todo_id, comment_key, target_number, thread_key, outcome, comment_created_at, recorded_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(project, todo_id, comment_key) DO UPDATE SET
                    outcome = excluded.outcome,
                    recorded_at = excluded.recorded_at",
                params![
                    receipt.project,
                    receipt.todo_id,
                    receipt.comment_key,
                    receipt.target_number,
                    receipt.thread_key,
                    MentionOutcome::HandedOver.as_str(),
                    receipt.comment_created_at,
                    now_str
                ],
            )
            .map_err(store_sqlite_err(&path))?;
            let advance = match tx
                .query_row(
                    "SELECT last_comment_at FROM github_mention_cursors
                     WHERE project = ?1 AND todo_id = ?2 AND thread_key = ?3",
                    params![receipt.project, receipt.todo_id, receipt.thread_key],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(store_sqlite_err(&path))?
            {
                None => true,
                Some(existing) => receipt.comment_created_at >= existing.as_str(),
            };
            if advance {
                tx.execute(
                    "INSERT INTO github_mention_cursors
                        (project, todo_id, thread_key, last_comment_key, last_comment_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(project, todo_id, thread_key) DO UPDATE SET
                        last_comment_key = excluded.last_comment_key,
                        last_comment_at = excluded.last_comment_at,
                        updated_at = excluded.updated_at",
                    params![
                        receipt.project,
                        receipt.todo_id,
                        receipt.thread_key,
                        receipt.comment_key,
                        receipt.comment_created_at,
                        now_str
                    ],
                )
                .map_err(store_sqlite_err(&path))?;
            }
            Ok::<_, StoreError>(())
        })
        .map_err(store_err)
    }

    /// Records a non-handover mention receipt (`fixed_reply`,
    /// `collaborators_only`, `ignored_bot`) under `state/github-mentions.lock`.
    pub fn record_seen_outcome(
        &self,
        receipt: SeenReceipt<'_>,
        outcome: MentionOutcome,
    ) -> Result<(), WorkError> {
        let mut db = StoreDb::open(&store(&self.home)).map_err(store_err)?;
        let path = db.path().to_path_buf();
        let now_str = receipt.now.to_string();
        db.write(|tx| {
            tx.execute(
                "INSERT INTO github_mentions_seen
                    (project, todo_id, comment_key, target_number, thread_key, outcome, comment_created_at, recorded_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(project, todo_id, comment_key) DO UPDATE SET
                    outcome = excluded.outcome,
                    recorded_at = excluded.recorded_at",
                params![
                    receipt.project,
                    receipt.todo_id,
                    receipt.comment_key,
                    receipt.target_number,
                    receipt.thread_key,
                    outcome.as_str(),
                    receipt.comment_created_at,
                    now_str
                ],
            )
            .map_err(store_sqlite_err(&path))?;
            Ok::<_, StoreError>(())
        })
        .map_err(store_err)
    }

    /// Updates a surface's conditional validators under
    /// `state/github-mentions.lock`. Whenever `since_ts` advances past the
    /// stored `since_ts`, clears `etag` so the next request with the newer
    /// query parameter never pairs it with an earlier `ETag`.
    pub fn update_surface_validator(
        &self,
        key: SurfaceKey<'_>,
        validator: &SurfaceValidator,
        now: Timestamp,
    ) -> Result<(), WorkError> {
        let mut db = StoreDb::open(&store(&self.home)).map_err(store_err)?;
        let path = db.path().to_path_buf();
        let now_str = now.to_string();
        db.write(|tx| {
            let prev_since: Option<String> = tx
                .query_row(
                    "SELECT since_ts FROM github_mention_surfaces
                     WHERE project = ?1 AND todo_id = ?2 AND surface_kind = ?3 AND target_number = ?4",
                    params![key.project, key.todo_id, key.surface_kind, key.target_number],
                    |row| row.get(0),
                )
                .optional()
                .map_err(store_sqlite_err(&path))?
                .flatten();
            let since_advanced = match (&prev_since, validator.since_ts.as_deref()) {
                (None, Some(_)) => true,
                (Some(old), Some(new)) => new > old.as_str(),
                _ => false,
            };
            let stored_etag = if since_advanced {
                None
            } else {
                validator.etag.as_deref()
            };
            let stored_since = match (prev_since.as_deref(), validator.since_ts.as_deref()) {
                (Some(old), Some(new)) if old > new => Some(old),
                (_, Some(new)) => Some(new),
                (old, None) => old,
            };
            tx.execute(
                "INSERT INTO github_mention_surfaces
                    (project, todo_id, surface_kind, target_number, etag, since_ts, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(project, todo_id, surface_kind, target_number) DO UPDATE SET
                    etag = excluded.etag,
                    since_ts = excluded.since_ts,
                    updated_at = excluded.updated_at",
                params![
                    key.project,
                    key.todo_id,
                    key.surface_kind,
                    key.target_number,
                    stored_etag,
                    stored_since,
                    now_str
                ],
            )
            .map_err(store_sqlite_err(&path))?;
            Ok::<_, StoreError>(())
        })
        .map_err(store_err)
    }

    /// Clears cached surface `ETag`s for `(project, todo_id)` (used when a
    /// withdrawal intent is refused/removed or a todo is reactivated).
    /// Idempotent and avoids creating the database when absent.
    pub fn clear_surface_etags(
        &self,
        project: &str,
        todo_id: &str,
        now: Timestamp,
    ) -> Result<(), WorkError> {
        let descriptor = store(&self.home);
        if !descriptor.file.exists() {
            return Ok(());
        }
        let mut db = StoreDb::open(&descriptor).map_err(store_err)?;
        let path = db.path().to_path_buf();
        let now_str = now.to_string();
        db.write(|tx| {
            tx.execute(
                "UPDATE github_mention_surfaces SET etag = NULL, updated_at = ?3
                 WHERE project = ?1 AND todo_id = ?2",
                params![project, todo_id, now_str],
            )
            .map_err(store_sqlite_err(&path))?;
            Ok::<_, StoreError>(())
        })
        .map_err(store_err)
    }

    /// Idempotently removes all mention bookkeeping rows for `(project, todo_id)`
    /// across all three tables on delivery or withdrawal purge.
    pub fn prune_todo(&self, project: &str, todo_id: &str) -> Result<(), WorkError> {
        let descriptor = store(&self.home);
        if !descriptor.file.exists() {
            return Ok(());
        }
        let mut db = StoreDb::open(&descriptor).map_err(store_err)?;
        let path = db.path().to_path_buf();
        db.write(|tx| {
            tx.execute(
                "DELETE FROM github_mention_surfaces WHERE project = ?1 AND todo_id = ?2",
                params![project, todo_id],
            )
            .map_err(store_sqlite_err(&path))?;
            tx.execute(
                "DELETE FROM github_mentions_seen WHERE project = ?1 AND todo_id = ?2",
                params![project, todo_id],
            )
            .map_err(store_sqlite_err(&path))?;
            tx.execute(
                "DELETE FROM github_mention_cursors WHERE project = ?1 AND todo_id = ?2",
                params![project, todo_id],
            )
            .map_err(store_sqlite_err(&path))?;
            Ok::<_, StoreError>(())
        })
        .map_err(store_err)
    }
}

fn store_err(error: StoreError) -> WorkError {
    WorkError::StateDb(StateDbError::from(error))
}

fn store_sqlite_err(path: &Path) -> impl Fn(rusqlite::Error) -> StoreError + '_ {
    move |source| StoreError::Sqlite {
        store: NAME,
        path: path.to_path_buf(),
        source,
    }
}

fn sqlite_err(path: &Path) -> impl Fn(rusqlite::Error) -> WorkError + '_ {
    move |source| WorkError::StateDb(StateDbError::sqlite(path)(source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_store_tracks_validators_seen_cursors_and_prunes_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let ms = MentionsStore::new(home.clone());
        let t1 = Timestamp::from_second(1_800_000_000).unwrap();
        let t2 = Timestamp::from_second(1_800_000_060).unwrap();
        let surface = SurfaceKey {
            project: "demo",
            todo_id: "todo-1",
            surface_kind: "issue_comments",
            target_number: 10,
        };

        // Lock-free reads on absent DB create no files and return empty.
        assert_eq!(ms.surface_validator(surface).unwrap(), None);
        assert!(
            !ms.is_handed_over("demo", "todo-1", "issue-comment:1")
                .unwrap()
        );
        assert!(!home.github_mentions_db_file().exists());

        // Surface validator sets ETag and clears ETag when since_ts advances.
        ms.update_surface_validator(
            surface,
            &SurfaceValidator {
                etag: Some("\"e1\"".into()),
                since_ts: None,
            },
            t1,
        )
        .unwrap();
        assert_eq!(
            ms.surface_validator(surface).unwrap(),
            Some(SurfaceValidator {
                etag: Some("\"e1\"".into()),
                since_ts: None,
            })
        );
        ms.update_surface_validator(
            surface,
            &SurfaceValidator {
                etag: Some("\"e2\"".into()),
                since_ts: Some("2026-12-05T00:00:00Z".into()),
            },
            t2,
        )
        .unwrap();
        assert_eq!(
            ms.surface_validator(surface).unwrap(),
            Some(SurfaceValidator {
                etag: None,
                since_ts: Some("2026-12-05T00:00:00Z".into()),
            })
        );

        // Recording handed_over advances cursor and records seen receipt.
        ms.record_handed_over_and_cursor(SeenReceipt {
            project: "demo",
            todo_id: "todo-1",
            comment_key: "issue-comment:5",
            target_number: 10,
            thread_key: "issue:10",
            comment_created_at: "2026-12-05T00:01:00Z",
            now: t2,
        })
        .unwrap();
        assert!(
            ms.is_handed_over("demo", "todo-1", "issue-comment:5")
                .unwrap()
        );
        assert_eq!(
            ms.thread_cursor("demo", "todo-1", "issue:10").unwrap(),
            Some(ThreadCursor {
                last_comment_key: "issue-comment:5".into(),
                last_comment_at: "2026-12-05T00:01:00Z".into(),
            })
        );

        // Clearing ETag and pruning removes all rows for todo-1 idempotently.
        ms.clear_surface_etags("demo", "todo-1", t2).unwrap();
        ms.prune_todo("demo", "todo-1").unwrap();
        assert!(ms.all_seen_keys("demo", "todo-1").unwrap().is_empty());
        assert_eq!(
            ms.thread_cursor("demo", "todo-1", "issue:10").unwrap(),
            None
        );
        assert_eq!(ms.surface_validator(surface).unwrap(), None);
    }
}
