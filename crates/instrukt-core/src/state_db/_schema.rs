//! The state database's schema: the baseline that creates it at its
//! version, and each later version's migration, oldest first. instrukt owns
//! every one; each migration moves the schema forward by one version and is
//! never edited once shipped. Tables and columns are the `state-database`
//! spec's.

use std::num::NonZeroU32;

/// One migration: a script, or a step that looks at the database first.
pub enum Migration {
    Sql(&'static str),
    Step(fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>),
}

/// A store's schema: the script that creates an empty store at the
/// `baseline` version, and the migrations of each version after it, oldest
/// first. A store below the baseline is refused; its schema version is the
/// baseline plus the count of later migrations. A stored version of 0 is a
/// store not created yet, so no baseline is 0.
#[derive(Clone, Copy)]
pub struct Schema {
    pub baseline: NonZeroU32,
    pub create: &'static str,
    pub migrations: &'static [Migration],
}

impl Schema {
    /// The schema version this build writes.
    pub fn version(&self) -> u32 {
        self.baseline.get() + self.migrations.len() as u32
    }

    /// `version` as the baseline of a schema declared as a constant, where
    /// a version of 0 fails to compile.
    pub const fn baseline(version: u32) -> NonZeroU32 {
        match NonZeroU32::new(version) {
            Some(baseline) => baseline,
            None => unreachable!(),
        }
    }
}

/// The state database's schema this build ships.
pub(super) const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(45),
    create: include_str!("schema-v45.sql"),
    migrations: &[
        Migration::Sql("DROP TABLE company_issuers;"),
        Migration::Step(drop_delivery_bookkeeping),
        Migration::Sql(
            "CREATE TABLE worktree_submissions (
                 project       TEXT NOT NULL,
                 worktree      TEXT NOT NULL,
                 submission_id TEXT NOT NULL,
                 branch        TEXT NOT NULL,
                 head          TEXT NOT NULL,
                 session       TEXT,
                 submitted_at  TEXT NOT NULL,
                 PRIMARY KEY (project, worktree)
             );
             CREATE INDEX worktree_submissions_project ON worktree_submissions (project);",
        ),
        Migration::Step(migrate_v49_github_mentions),
    ],
};

/// Version 47: the event streams hold delivery bookkeeping, so its six
/// tables go. Refused, naming each count, while retries or parkings are
/// still in progress: the build that wrote them drains them first.
fn drop_delivery_bookkeeping(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    let count = |table: &str| -> rusqlite::Result<u64> {
        tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
    };
    let (attempts, parkings) = (count("event_attempts")?, count("event_parking")?);
    if attempts > 0 || parkings > 0 {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),
            Some(format!(
                "{attempts} event retries and {parkings} parkings are still in progress; let the earlier build drain them before this one"
            )),
        ));
    }
    tx.execute_batch(
        "DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
         DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;",
    )
}

/// Version 49: retire `/instrukt` issue commands (`inbound_commands`,
/// `reflections.comments_since`, numeric `stamps.source_comment`), backfill
/// canonical `stamps.source_comment_key`, normalize pre-v49 `approval` and
/// `changes_requested` `evidence` JSON rows in place, add
/// `runtime_inputs.dispatch_command_id` for idempotent GitHub-mention sends,
/// and add the four consolidated `work`-owned GitHub-mention bookkeeping tables
/// (`github_mention_surfaces`, `github_mentions_seen`, `github_mention_cursors`,
/// `github_mention_dedupe`).
fn migrate_v49_github_mentions(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE stamps ADD COLUMN source_comment_key TEXT;
         UPDATE stamps
            SET source_comment_key = 'issue-comment:' || CAST(source_comment AS TEXT)
          WHERE source_comment IS NOT NULL;",
    )?;
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT rowid, evidence FROM stamps WHERE fact IN ('approval', 'changes_requested')",
        )?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    {
        let mut update = tx.prepare("UPDATE stamps SET evidence = ?1 WHERE rowid = ?2")?;
        for (rowid, evidence) in rows {
            let mut value: serde_json::Value = serde_json::from_str(&evidence).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                )
            })?;
            if let Some(obj) = value.as_object_mut() {
                for key in ["decision_words", "source_comment_url", "writers"] {
                    obj.entry(key).or_insert(serde_json::Value::Null);
                }
            }
            update.execute(rusqlite::params![value.to_string(), rowid])?;
        }
    }
    tx.execute_batch(
        "DROP INDEX IF EXISTS stamps_decision_source;
         ALTER TABLE stamps DROP COLUMN source_comment;
         CREATE UNIQUE INDEX stamps_decision_source_key
            ON stamps (todo_id, source_comment_key)
          WHERE source_comment_key IS NOT NULL;
         DROP TABLE inbound_commands;
         ALTER TABLE reflections DROP COLUMN comments_since;
         ALTER TABLE runtime_inputs ADD COLUMN dispatch_command_id TEXT;
         CREATE INDEX runtime_inputs_dispatch_command
            ON runtime_inputs (runtime, session, dispatch_command_id)
          WHERE dispatch_command_id IS NOT NULL;
         CREATE TABLE github_mention_surfaces (
             todo_id       TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
             surface_kind  TEXT NOT NULL,
             target_number INTEGER NOT NULL,
             etag          TEXT,
             since_ts      TEXT,
             updated_at    TEXT NOT NULL,
             PRIMARY KEY (todo_id, surface_kind)
         );
         CREATE TABLE github_mentions_seen (
             todo_id            TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
             comment_key        TEXT NOT NULL,
             target_number      INTEGER NOT NULL,
             thread_key         TEXT NOT NULL,
             outcome            TEXT NOT NULL,
             comment_created_at TEXT NOT NULL,
             recorded_at        TEXT NOT NULL,
             PRIMARY KEY (todo_id, comment_key)
         );
         CREATE TABLE github_mention_cursors (
             todo_id          TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
             thread_key       TEXT NOT NULL,
             last_comment_key TEXT NOT NULL,
             last_comment_at  TEXT NOT NULL,
             updated_at       TEXT NOT NULL,
             PRIMARY KEY (todo_id, thread_key)
         );
         CREATE TABLE github_mention_dedupe (
             todo_id       TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
             kind          TEXT NOT NULL CHECK (kind IN ('collaborators_only', 'screening_escalation')),
             target_number INTEGER NOT NULL,
             dedupe_key    TEXT NOT NULL,
             recorded_at   TEXT NOT NULL,
             PRIMARY KEY (todo_id, kind, target_number, dedupe_key)
         );",
    )
}
