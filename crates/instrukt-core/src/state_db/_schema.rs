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
        Migration::Sql(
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
             DROP TABLE review_asks;
             DELETE FROM runtime_inputs WHERE kind IN ('review_ask', 'verdict');",
        ),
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
