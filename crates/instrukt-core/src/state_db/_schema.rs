//! The state database's schema: the baseline that creates it at its
//! version, and each later version's migration, oldest first. instrukt owns
//! every one; each migration moves the schema forward by one version and is
//! never edited once shipped. Tables and columns are the `state-database`
//! spec's.

use std::num::NonZeroU32;

use rusqlite::{OptionalExtension, params};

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
        Migration::Step(consolidate_review_schema),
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
/// `runtime_inputs.dispatch_command_id` + `runtime_inputs_github_mention_id`
/// for idempotent GitHub-mention delivery and handover lookups, and add the
/// single compact `work`-owned `github_mention_cursors` table.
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
         CREATE INDEX runtime_inputs_github_mention_id
            ON runtime_inputs (input_id)
          WHERE kind = 'github_mention';
         CREATE TABLE github_mention_cursors (
             todo_id          TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
             scope_key        TEXT NOT NULL,
             target_number    INTEGER NOT NULL,
             last_comment_key TEXT NOT NULL,
             last_comment_at  TEXT NOT NULL,
             PRIMARY KEY (todo_id, scope_key)
         );",
    )
}

/// Version 50: consolidate review evidence tables into `state/instrukt.db`,
/// drop the retired `review_asks` table, and migrate leadership of any pre-v50
/// mixed `runtime_inputs` delivery group whose leader is a retired
/// `review_ask`/`verdict` row to its earliest surviving member before removing
/// retired rows.
fn consolidate_review_schema(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE review_settlements (
             id         INTEGER PRIMARY KEY,
             project    TEXT NOT NULL,
             commit_id  TEXT NOT NULL,
             standing   TEXT NOT NULL CHECK (standing IN ('stands', 'handed_off', 'set_aside')),
             cause      TEXT,
             changed_at TEXT NOT NULL
         );
         CREATE UNIQUE INDEX review_settlements_stands ON review_settlements (project, commit_id) WHERE standing = 'stands';
         CREATE INDEX review_settlements_commit ON review_settlements (project, commit_id);
         CREATE TABLE review_versions (
             settlement_id     INTEGER NOT NULL REFERENCES review_settlements (id) ON DELETE CASCADE,
             number            INTEGER NOT NULL,
             verdict           TEXT NOT NULL CHECK (verdict IN ('approve', 'needs_work')),
             name              TEXT NOT NULL,
             report            TEXT NOT NULL,
             reviewer          TEXT NOT NULL,
             entered_by        TEXT,
             base              TEXT NOT NULL,
             base_on_canonical INTEGER NOT NULL,
             request           INTEGER,
             unattributed      TEXT NOT NULL,
             moment            TEXT NOT NULL,
             recorded_at       TEXT NOT NULL,
             recorded_on       TEXT NOT NULL,
             PRIMARY KEY (settlement_id, number)
         );
         CREATE INDEX review_versions_name ON review_versions (name);
         CREATE TABLE review_exemptions (
             project       TEXT NOT NULL,
             commit_id     TEXT NOT NULL,
             basis         TEXT NOT NULL,
             declared_by   TEXT,
             names_session INTEGER NOT NULL,
             recorded_at   TEXT NOT NULL,
             recorded_on   TEXT NOT NULL,
             PRIMARY KEY (project, commit_id)
         );
         CREATE TABLE review_derived_approvals (
             project      TEXT NOT NULL,
             candidate    TEXT NOT NULL,
             canonical    TEXT NOT NULL,
             coverage     TEXT NOT NULL,
             name         TEXT NOT NULL,
             moment       TEXT NOT NULL,
             recorded_at  TEXT NOT NULL,
             withdrawn_at TEXT,
             uncovered    TEXT,
             imported     INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (project, candidate)
         );
         CREATE INDEX events_name_project ON events (name, project);
         DROP TABLE review_asks;",
    )?;

    struct RetiredLeader {
        runtime: String,
        session: String,
        input_id: String,
        selected_content: Option<String>,
        waiting: i64,
        retry_blocked: i64,
        accepted_at: Option<String>,
        evidence_source: Option<String>,
        evidence_at: Option<String>,
        entered_run: Option<String>,
        replayed_run: Option<String>,
        watch_run: i64,
    }

    let leaders: Vec<RetiredLeader> = {
        let mut stmt = tx.prepare(
            "SELECT runtime, session, input_id, selected_content, waiting, retry_blocked,
                    accepted_at, evidence_source, evidence_at, entered_run, replayed_run, watch_run
             FROM runtime_inputs
             WHERE kind IN ('review_ask', 'verdict')
               AND group_id = input_id",
        )?;
        stmt.query_map([], |row| {
            Ok(RetiredLeader {
                runtime: row.get(0)?,
                session: row.get(1)?,
                input_id: row.get(2)?,
                selected_content: row.get(3)?,
                waiting: row.get(4)?,
                retry_blocked: row.get(5)?,
                accepted_at: row.get(6)?,
                evidence_source: row.get(7)?,
                evidence_at: row.get(8)?,
                entered_run: row.get(9)?,
                replayed_run: row.get(10)?,
                watch_run: row.get(11)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };

    for leader in leaders {
        let survivor: Option<String> = tx
            .query_row(
                "SELECT input_id
                 FROM runtime_inputs
                 WHERE runtime = ?1
                   AND session = ?2
                   AND group_id = ?3
                   AND kind NOT IN ('review_ask', 'verdict')
                 ORDER BY rowid
                 LIMIT 1",
                params![leader.runtime, leader.session, leader.input_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(survivor_id) = survivor {
            // Release the unique waiting slot on the retiring leader before
            // transferring it to the promoted survivor.
            tx.execute(
                "UPDATE runtime_inputs
                 SET waiting = 0
                 WHERE runtime = ?1 AND session = ?2 AND input_id = ?3",
                params![leader.runtime, leader.session, leader.input_id],
            )?;
            tx.execute(
                "UPDATE runtime_inputs
                 SET selected_content = COALESCE(?4, selected_content),
                     waiting = MAX(waiting, ?5),
                     retry_blocked = MAX(retry_blocked, ?6),
                     accepted_at = COALESCE(accepted_at, ?7),
                     evidence_source = COALESCE(evidence_source, ?8),
                     evidence_at = COALESCE(evidence_at, ?9),
                     entered_run = COALESCE(entered_run, ?10),
                     replayed_run = COALESCE(replayed_run, ?11),
                     watch_run = MAX(watch_run, ?12)
                 WHERE runtime = ?1 AND session = ?2 AND input_id = ?3",
                params![
                    leader.runtime,
                    leader.session,
                    survivor_id,
                    leader.selected_content,
                    leader.waiting,
                    leader.retry_blocked,
                    leader.accepted_at,
                    leader.evidence_source,
                    leader.evidence_at,
                    leader.entered_run,
                    leader.replayed_run,
                    leader.watch_run,
                ],
            )?;
            tx.execute(
                "UPDATE runtime_inputs
                 SET group_id = ?4
                 WHERE runtime = ?1
                   AND session = ?2
                   AND group_id = ?3
                   AND kind NOT IN ('review_ask', 'verdict')",
                params![leader.runtime, leader.session, leader.input_id, survivor_id],
            )?;
        }
    }

    tx.execute(
        "DELETE FROM runtime_inputs WHERE kind IN ('review_ask', 'verdict')",
        [],
    )?;

    // Defensive hygiene sweep: any surviving active row whose group leader no
    // longer exists resets to pending so it is never stranded.
    tx.execute(
        "UPDATE runtime_inputs
         SET state = 'pending',
             group_id = NULL,
             waiting = 0,
             selected_content = NULL,
             retry_blocked = 0
         WHERE state IN ('selected', 'accepted')
           AND group_id IS NOT NULL
           AND NOT EXISTS (
               SELECT 1
               FROM runtime_inputs AS leader
               WHERE leader.runtime = runtime_inputs.runtime
                 AND leader.session = runtime_inputs.session
                 AND leader.input_id = runtime_inputs.group_id
           )",
        [],
    )?;

    Ok(())
}
