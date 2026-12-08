//! The activity store `state/activity.db`
//! (`project/instrukt/spec/domain/work`, `project/instrukt/adr/0007-separate-activity-store-for-evaluation-evidence`):
//! one SQLite file in WAL mode, serialized under `state/activity.lock`, holding
//! governed actions, runner session attributions, and compact runtime activity.
//!
//! Reads use lock-free sidecar-free snapshots (`StoreAccess::Snapshot`). Hot
//! writes (governed actions and session attribution) open with `SyncMode::Normal`
//! and a bounded 250 ms lock and busy wait; background capture batches and
//! upgrade-boundary migrations open with `SyncMode::Full` and a 5 s lock wait.

mod _attribution;
mod _capture;
mod _record;
mod _schema;

pub use _attribution::WorkSessionAttribution;
pub use _capture::WorkBehavioralExtraction;
pub use _record::{ActionOutcome, GovernedAction, GovernedEntry, OutcomeCode, record_best_effort};
pub use instrukt_runtime::behavioral::{RuntimeActKind, RuntimeActStatus};

use std::fmt;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use instrukt_core::home::{Home, StoreAccess};
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{self, Connection, OptionalExtension as _, params};
use instrukt_core::state_db::{Store, StoreDb, StoreError, StoreLock, SyncMode};
use jiff::Timestamp;

/// Store name reported in [`StoreError`] messages.
const ACTIVITY_STORE: &str = "the activity store";

/// Lock wait for background capture batches, upgrades and `install --check`.
const BATCH_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// Lock and SQLite busy wait for hot governed-action and attribution writes.
const HOT_TIMEOUT: Duration = Duration::from_millis(250);

/// Why an activity-store operation failed.
#[derive(Debug, thiserror::Error)]
pub enum ActivityError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("activity store query failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("invalid activity store value: {0}")]
    Invalid(String),
}

/// Which scope an activity entry belongs to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntryScope {
    Project(ProjectSlug),
    Company(ProjectSlug),
    Global,
}

impl EntryScope {
    pub fn as_columns(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Project(slug) => ("project", Some(slug.as_str())),
            Self::Company(slug) => ("company", Some(slug.as_str())),
            Self::Global => ("global", None),
        }
    }

    pub fn from_columns(kind: Option<&str>, slug: Option<&str>) -> Result<Self, ActivityError> {
        match (kind, slug) {
            (Some("project"), Some(slug)) => ProjectSlug::parse(slug)
                .map(Self::Project)
                .map_err(|e| ActivityError::Invalid(format!("project slug {slug:?}: {e}"))),
            (Some("company"), Some(slug)) => ProjectSlug::parse(slug)
                .map(Self::Company)
                .map_err(|e| ActivityError::Invalid(format!("company slug {slug:?}: {e}"))),
            (Some("global") | None, None) => Ok(Self::Global),
            (kind, slug) => Err(ActivityError::Invalid(format!(
                "invalid scope ({kind:?}, {slug:?})"
            ))),
        }
    }
}

/// Closed outcome of examining one runtime session revision during capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExaminedFacts {
    Retained,
    ExaminedEmpty,
}

impl ExaminedFacts {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Retained => "retained",
            Self::ExaminedEmpty => "examined_empty",
        }
    }
}

impl fmt::Display for ExaminedFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ExaminedFacts {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "retained" => Ok(Self::Retained),
            "examined_empty" => Ok(Self::ExaminedEmpty),
            _ => Err(()),
        }
    }
}

/// One governed action to append to `governed_actions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GovernedActionRow {
    pub occurred_at: Timestamp,
    pub machine_id: String,
    pub session_id: Option<String>,
    pub role: Option<String>,
    pub human_involved: Option<bool>,
    pub scope: EntryScope,
    pub eval_fingerprint: Option<String>,
    pub action: GovernedAction,
    pub subject: Option<String>,
    pub outcome: ActionOutcome,
    pub code: Option<OutcomeCode>,
    pub result_ref: Option<String>,
}

/// One runner session attribution to upsert into `session_attributions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAttributionRow {
    pub session_id: String,
    pub attributed_at: Timestamp,
    pub role: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub model_version: Option<String>,
    pub scope: EntryScope,
    pub eval_fingerprint: Option<String>,
}

/// One captured runtime session header in `captured_sessions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedSessionRow {
    pub session_id: String,
    pub source: String,
    pub incarnation: String,
    pub scope: EntryScope,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub model_version: Option<String>,
    pub updated_at: Timestamp,
}

/// One compact runtime act in `runtime_acts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeActRow {
    pub session_id: String,
    pub native_item_id: String,
    pub kind: RuntimeActKind,
    pub target: Option<String>,
    pub status: RuntimeActStatus,
    pub exit_code: Option<i32>,
    pub occurred_at: Timestamp,
}

/// One examined revision entry in `examined_revisions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExaminedRevisionRow {
    pub home: String,
    pub source: String,
    pub incarnation: String,
    pub session_id: String,
    pub execution_revision: String,
    pub facts: ExaminedFacts,
    pub examined_at: Timestamp,
}

/// One cursor position update for `capture_positions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturePositionUpdate<'a> {
    pub source: &'a str,
    pub incarnation: &'a str,
    pub position: &'a str,
    pub updated_at: Timestamp,
}

/// One capture batch committed atomically into `state/activity.db`.
#[derive(Debug, Clone)]
pub struct CaptureBatchWrite<'a> {
    pub sessions: &'a [CapturedSessionRow],
    pub acts: &'a [RuntimeActRow],
    pub examined: &'a [ExaminedRevisionRow],
    pub position: Option<CapturePositionUpdate<'a>>,
}

/// Full lock-free snapshot of the activity store for evaluation reads.
#[derive(Debug, Default, Clone)]
pub struct ActivitySnapshot {
    pub governed_actions: Vec<GovernedActionRow>,
    pub session_attributions: Vec<SessionAttributionRow>,
    pub captured_sessions: Vec<CapturedSessionRow>,
    pub runtime_acts: Vec<RuntimeActRow>,
}

/// Descriptor for `state/activity.db` used by capture batches, the upgrade
/// boundary (`module_stores`), and `install --check` (5 s lock wait).
pub fn store(home: &Home) -> Store {
    Store {
        name: ACTIVITY_STORE,
        file: home.activity_db_file(),
        lock: StoreLock::Exclusive(home.activity_lock_file(), BATCH_LOCK_TIMEOUT),
        schema: _schema::SCHEMA,
    }
}

/// Descriptor for `state/activity.db` used by hot CLI governed-action and
/// runner session-attribution writes (250 ms lock wait).
pub fn hot_store(home: &Home) -> Store {
    Store {
        name: ACTIVITY_STORE,
        file: home.activity_db_file(),
        lock: StoreLock::Exclusive(home.activity_lock_file(), HOT_TIMEOUT),
        schema: _schema::SCHEMA,
    }
}

/// Typed read/write interface over `state/activity.db`.
pub struct ActivityStore;

impl ActivityStore {
    /// Opens `state/activity.db` for a hot write (`SyncMode::Normal`, 250 ms
    /// lock and SQLite busy timeout).
    pub fn open_hot(home: &Home) -> Result<StoreDb, StoreError> {
        StoreDb::open_with_options(&hot_store(home), SyncMode::Normal, HOT_TIMEOUT)
    }

    /// Opens `state/activity.db` for a batch write (`SyncMode::Full`, 5 s lock
    /// wait, 10 s SQLite busy timeout).
    pub fn open_batch(home: &Home) -> Result<StoreDb, StoreError> {
        StoreDb::open(&store(home))
    }

    /// Opens `state/activity.db` lock-free through a sidecar-free snapshot;
    /// returns `Ok(None)` when the store does not exist yet.
    pub fn read_snapshot(home: &Home) -> Result<Option<Connection>, StoreError> {
        store(home).read(StoreAccess::Snapshot)
    }

    /// Appends one governed-action entry in a single short hot transaction.
    pub fn append_governed(home: &Home, row: &GovernedActionRow) -> Result<i64, ActivityError> {
        let mut db = Self::open_hot(home)?;
        let (scope_kind, scope_slug) = row.scope.as_columns();
        let human_involved = row.human_involved.map(i64::from);
        let id = db.write(|tx| -> Result<i64, ActivityError> {
            tx.execute(
                "INSERT INTO governed_actions (
                     occurred_at, machine_id, session_id, role, human_involved,
                     scope_kind, scope_slug, eval_fingerprint, action, subject,
                     outcome, code, result_ref
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    row.occurred_at.to_string(),
                    row.machine_id,
                    row.session_id,
                    row.role,
                    human_involved,
                    scope_kind,
                    scope_slug,
                    row.eval_fingerprint,
                    row.action.as_str(),
                    row.subject,
                    row.outcome.as_str(),
                    row.code.map(OutcomeCode::as_str),
                    row.result_ref,
                ],
            )?;
            Ok(tx.last_insert_rowid())
        })?;
        Ok(id)
    }

    /// Upserts one runner session attribution in a single short hot transaction.
    pub fn record_attribution(
        home: &Home,
        row: &SessionAttributionRow,
    ) -> Result<(), ActivityError> {
        let mut db = Self::open_hot(home)?;
        let (scope_kind, scope_slug) = row.scope.as_columns();
        db.write(|tx| -> Result<(), ActivityError> {
            tx.execute(
                "INSERT INTO session_attributions (
                     session_id, attributed_at, role, provider, model, model_version,
                     scope_kind, scope_slug, eval_fingerprint
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(session_id) DO UPDATE SET
                     attributed_at    = excluded.attributed_at,
                     role             = excluded.role,
                     provider         = COALESCE(excluded.provider, session_attributions.provider),
                     model            = COALESCE(excluded.model, session_attributions.model),
                     model_version    = COALESCE(excluded.model_version, session_attributions.model_version),
                     scope_kind       = excluded.scope_kind,
                     scope_slug       = excluded.scope_slug,
                     eval_fingerprint = COALESCE(excluded.eval_fingerprint, session_attributions.eval_fingerprint)",
                params![
                    row.session_id,
                    row.attributed_at.to_string(),
                    row.role,
                    row.provider,
                    row.model,
                    row.model_version,
                    scope_kind,
                    scope_slug,
                    row.eval_fingerprint,
                ],
            )?;
            Ok(())
        })
    }

    /// Commits one background capture batch atomically (`SyncMode::Full`):
    /// captured sessions, deduplicated runtime acts (`INSERT OR IGNORE`),
    /// examined revisions, and optional cursor position advancement.
    pub fn commit_capture_batch(
        home: &Home,
        batch: &CaptureBatchWrite<'_>,
    ) -> Result<(), ActivityError> {
        let mut db = Self::open_batch(home)?;
        db.write(|tx| -> Result<(), ActivityError> {
            for session in batch.sessions {
                let (scope_kind, scope_slug) = session.scope.as_columns();
                tx.execute(
                    "INSERT INTO captured_sessions (
                         session_id, source, incarnation, scope_kind, scope_slug,
                         provider, model, model_version, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(session_id) DO UPDATE SET
                         source        = excluded.source,
                         incarnation   = excluded.incarnation,
                         scope_kind    = COALESCE(excluded.scope_kind, captured_sessions.scope_kind),
                         scope_slug    = COALESCE(excluded.scope_slug, captured_sessions.scope_slug),
                         provider      = COALESCE(excluded.provider, captured_sessions.provider),
                         model         = COALESCE(excluded.model, captured_sessions.model),
                         model_version = COALESCE(excluded.model_version, captured_sessions.model_version),
                         updated_at    = excluded.updated_at",
                    params![
                        session.session_id,
                        session.source,
                        session.incarnation,
                        scope_kind,
                        scope_slug,
                        session.provider,
                        session.model,
                        session.model_version,
                        session.updated_at.to_string(),
                    ],
                )?;
            }
            for act in batch.acts {
                tx.execute(
                    "INSERT OR IGNORE INTO runtime_acts (
                         session_id, native_item_id, kind, target, status, exit_code, occurred_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        act.session_id,
                        act.native_item_id,
                        act.kind.as_str(),
                        act.target,
                        act.status.as_str(),
                        act.exit_code,
                        act.occurred_at.to_string(),
                    ],
                )?;
            }
            for rev in batch.examined {
                tx.execute(
                    "INSERT INTO examined_revisions (
                         home, source, incarnation, session_id, execution_revision, facts, examined_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(home, source, incarnation, session_id) DO UPDATE SET
                         execution_revision = excluded.execution_revision,
                         facts              = excluded.facts,
                         examined_at        = excluded.examined_at",
                    params![
                        rev.home,
                        rev.source,
                        rev.incarnation,
                        rev.session_id,
                        rev.execution_revision,
                        rev.facts.as_str(),
                        rev.examined_at.to_string(),
                    ],
                )?;
            }
            if let Some(pos) = &batch.position {
                tx.execute(
                    "INSERT INTO capture_positions (source, incarnation, position, updated_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(source, incarnation) DO UPDATE SET
                         position   = excluded.position,
                         updated_at = excluded.updated_at",
                    params![pos.source, pos.incarnation, pos.position, pos.updated_at.to_string()],
                )?;
            }
            Ok(())
        })
    }

    /// Reads the saved capture cursor position for `(source, incarnation)`
    /// lock-free; returns `Ok(None)` when absent.
    pub fn capture_position(
        home: &Home,
        source: &str,
        incarnation: &str,
    ) -> Result<Option<String>, ActivityError> {
        let Some(conn) = Self::read_snapshot(home)? else {
            return Ok(None);
        };
        let pos = conn
            .query_row(
                "SELECT position FROM capture_positions WHERE source = ?1 AND incarnation = ?2",
                params![source, incarnation],
                |row| row.get(0),
            )
            .optional()?;
        Ok(pos)
    }

    /// Reads the most recently updated `(incarnation, position)` cursor for
    /// `source` lock-free; returns `Ok(None)` when absent.
    pub fn latest_capture_position(
        home: &Home,
        source: &str,
    ) -> Result<Option<(String, String)>, ActivityError> {
        let Some(conn) = Self::read_snapshot(home)? else {
            return Ok(None);
        };
        let pos = conn
            .query_row(
                "SELECT incarnation, position FROM capture_positions
                 WHERE source = ?1
                 ORDER BY updated_at DESC
                 LIMIT 1",
                params![source],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(pos)
    }

    /// Looks up the examined revision for one `(home, source, incarnation, session)`
    /// lock-free.
    pub fn examined_revision(
        home: &Home,
        home_root: &Path,
        source: &str,
        incarnation: &str,
        session_id: &str,
    ) -> Result<Option<ExaminedRevisionRow>, ActivityError> {
        let Some(conn) = Self::read_snapshot(home)? else {
            return Ok(None);
        };
        Self::examined_revision_on(&conn, home_root, source, incarnation, session_id)
    }

    /// Looks up the examined revision for one `(home, source, incarnation, session)`
    /// using an already-open read-only snapshot connection.
    pub fn examined_revision_on(
        conn: &Connection,
        home_root: &Path,
        source: &str,
        incarnation: &str,
        session_id: &str,
    ) -> Result<Option<ExaminedRevisionRow>, ActivityError> {
        let home_str = home_root.to_string_lossy();
        let row = conn
            .query_row(
                "SELECT home, source, incarnation, session_id, execution_revision, facts, examined_at
                 FROM examined_revisions
                 WHERE home = ?1 AND source = ?2 AND incarnation = ?3 AND session_id = ?4",
                params![home_str.as_ref(), source, incarnation, session_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()?;
        row.map(
            |(home, source, incarnation, session_id, execution_revision, facts, examined_at)| {
                let examined_at = parse_timestamp(&examined_at)?;
                let facts = facts
                    .parse::<ExaminedFacts>()
                    .map_err(|()| ActivityError::Invalid(format!("examined facts {facts:?}")))?;
                Ok(ExaminedRevisionRow {
                    home,
                    source,
                    incarnation,
                    session_id,
                    execution_revision,
                    facts,
                    examined_at,
                })
            },
        )
        .transpose()
    }

    /// Reads the entire evaluation dataset from `state/activity.db` lock-free
    /// through one sidecar-free snapshot; returns an empty snapshot when the
    /// file does not exist yet.
    pub fn read_all(home: &Home) -> Result<ActivitySnapshot, ActivityError> {
        let Some(conn) = Self::read_snapshot(home)? else {
            return Ok(ActivitySnapshot::default());
        };
        let governed_actions = read_governed_actions(&conn)?;
        let session_attributions = read_session_attributions(&conn)?;
        let captured_sessions = read_captured_sessions(&conn)?;
        let runtime_acts = read_runtime_acts(&conn)?;
        Ok(ActivitySnapshot {
            governed_actions,
            session_attributions,
            captured_sessions,
            runtime_acts,
        })
    }
}

fn parse_timestamp(raw: &str) -> Result<Timestamp, ActivityError> {
    raw.parse::<Timestamp>()
        .map_err(|e| ActivityError::Invalid(format!("timestamp {raw:?}: {e}")))
}

fn read_governed_actions(conn: &Connection) -> Result<Vec<GovernedActionRow>, ActivityError> {
    let mut stmt = conn.prepare(
        "SELECT occurred_at, machine_id, session_id, role, human_involved,
                scope_kind, scope_slug, eval_fingerprint, action, subject,
                outcome, code, result_ref
         FROM governed_actions
         ORDER BY occurred_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<i64>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, String>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, Option<String>>(11)?,
            row.get::<_, Option<String>>(12)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (
            occurred_at,
            machine_id,
            session_id,
            role,
            human_involved,
            scope_kind,
            scope_slug,
            eval_fingerprint,
            action,
            subject,
            outcome,
            code,
            result_ref,
        ) = row?;
        let action = action
            .parse::<GovernedAction>()
            .map_err(|()| ActivityError::Invalid(format!("governed action {action:?}")))?;
        let outcome = outcome
            .parse::<ActionOutcome>()
            .map_err(|()| ActivityError::Invalid(format!("action outcome {outcome:?}")))?;
        let code = code
            .map(|c| {
                c.parse::<OutcomeCode>()
                    .map_err(|()| ActivityError::Invalid(format!("outcome code {c:?}")))
            })
            .transpose()?;
        out.push(GovernedActionRow {
            occurred_at: parse_timestamp(&occurred_at)?,
            machine_id,
            session_id,
            role,
            human_involved: human_involved.map(|v| v != 0),
            scope: EntryScope::from_columns(scope_kind.as_deref(), scope_slug.as_deref())?,
            eval_fingerprint,
            action,
            subject,
            outcome,
            code,
            result_ref,
        });
    }
    Ok(out)
}

fn read_session_attributions(
    conn: &Connection,
) -> Result<Vec<SessionAttributionRow>, ActivityError> {
    let mut stmt = conn.prepare(
        "SELECT session_id, attributed_at, role, provider, model, model_version,
                scope_kind, scope_slug, eval_fingerprint
         FROM session_attributions
         ORDER BY attributed_at ASC, session_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (
            session_id,
            attributed_at,
            role,
            provider,
            model,
            model_version,
            scope_kind,
            scope_slug,
            eval_fingerprint,
        ) = row?;
        out.push(SessionAttributionRow {
            session_id,
            attributed_at: parse_timestamp(&attributed_at)?,
            role,
            provider,
            model,
            model_version,
            scope: EntryScope::from_columns(scope_kind.as_deref(), scope_slug.as_deref())?,
            eval_fingerprint,
        });
    }
    Ok(out)
}

fn read_captured_sessions(conn: &Connection) -> Result<Vec<CapturedSessionRow>, ActivityError> {
    let mut stmt = conn.prepare(
        "SELECT session_id, source, incarnation, scope_kind, scope_slug,
                provider, model, model_version, updated_at
         FROM captured_sessions
         ORDER BY updated_at ASC, session_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, String>(8)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (
            session_id,
            source,
            incarnation,
            scope_kind,
            scope_slug,
            provider,
            model,
            model_version,
            updated_at,
        ) = row?;
        out.push(CapturedSessionRow {
            session_id,
            source,
            incarnation,
            scope: EntryScope::from_columns(scope_kind.as_deref(), scope_slug.as_deref())?,
            provider,
            model,
            model_version,
            updated_at: parse_timestamp(&updated_at)?,
        });
    }
    Ok(out)
}

fn read_runtime_acts(conn: &Connection) -> Result<Vec<RuntimeActRow>, ActivityError> {
    let mut stmt = conn.prepare(
        "SELECT session_id, native_item_id, kind, target, status, exit_code, occurred_at
         FROM runtime_acts
         ORDER BY occurred_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<i32>>(5)?,
            row.get::<_, String>(6)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (session_id, native_item_id, kind, target, status, exit_code, occurred_at) = row?;
        let kind = kind
            .parse::<RuntimeActKind>()
            .map_err(|()| ActivityError::Invalid(format!("runtime act kind {kind:?}")))?;
        let status = status
            .parse::<RuntimeActStatus>()
            .map_err(|()| ActivityError::Invalid(format!("runtime act status {status:?}")))?;
        out.push(RuntimeActRow {
            session_id,
            native_item_id,
            kind,
            target,
            status,
            exit_code,
            occurred_at: parse_timestamp(&occurred_at)?,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use instrukt_core::fsx::{FsError, LockGuard};
    use instrukt_core::state_db::Schema;

    use super::*;

    fn test_home() -> (tempfile::TempDir, Home) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        (dir, home)
    }

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn schema_v1_creates_tables_deduplicates_acts_and_reads_lock_free() {
        let (_dir, home) = test_home();
        assert!(ActivityStore::read_snapshot(&home).unwrap().is_none());

        let project = ProjectSlug::parse("demo").unwrap();
        let id = ActivityStore::append_governed(
            &home,
            &GovernedActionRow {
                occurred_at: ts("2026-12-08T08:00:00Z"),
                machine_id: "m1".into(),
                session_id: Some("s1".into()),
                role: Some("builder".into()),
                human_involved: Some(false),
                scope: EntryScope::Project(project.clone()),
                eval_fingerprint: Some("sha256:abc".into()),
                action: GovernedAction::DocsGet,
                subject: Some("general/principle/stewardship".into()),
                outcome: ActionOutcome::Completed,
                code: None,
                result_ref: None,
            },
        )
        .unwrap();
        assert_eq!(id, 1);

        let batch_session = CapturedSessionRow {
            session_id: "s1".into(),
            source: "t3:src1".into(),
            incarnation: "inc1".into(),
            scope: EntryScope::Project(project),
            provider: Some("anthropic".into()),
            model: Some("claude-sonnet".into()),
            model_version: Some("5.5".into()),
            updated_at: ts("2026-12-08T08:01:00Z"),
        };
        let act = RuntimeActRow {
            session_id: "s1".into(),
            native_item_id: "item-1".into(),
            kind: RuntimeActKind::CommandExecution,
            target: Some("git status".into()),
            status: RuntimeActStatus::Completed,
            exit_code: Some(0),
            occurred_at: ts("2026-12-08T08:00:30Z"),
        };
        let rev = ExaminedRevisionRow {
            home: home.root().to_string_lossy().into_owned(),
            source: "t3:src1".into(),
            incarnation: "inc1".into(),
            session_id: "s1".into(),
            execution_revision: "rev-1".into(),
            facts: ExaminedFacts::Retained,
            examined_at: ts("2026-12-08T08:01:00Z"),
        };
        let batch = CaptureBatchWrite {
            sessions: &[batch_session],
            acts: &[act.clone(), act],
            examined: &[rev],
            position: Some(CapturePositionUpdate {
                source: "t3:src1",
                incarnation: "inc1",
                position: "cursor-1",
                updated_at: ts("2026-12-08T08:01:00Z"),
            }),
        };
        ActivityStore::commit_capture_batch(&home, &batch).unwrap();
        // Committing the same batch again deduplicates on (session_id, native_item_id).
        ActivityStore::commit_capture_batch(&home, &batch).unwrap();

        // Hold the activity lock exclusively and verify snapshot reads stay lock-free.
        let _lock = LockGuard::acquire(&home.activity_lock_file(), Duration::from_secs(1)).unwrap();
        let snap = ActivityStore::read_all(&home).unwrap();
        assert_eq!(snap.governed_actions.len(), 1);
        assert_eq!(snap.captured_sessions.len(), 1);
        assert_eq!(snap.runtime_acts.len(), 1);
        assert_eq!(
            ActivityStore::capture_position(&home, "t3:src1", "inc1").unwrap(),
            Some("cursor-1".into())
        );
        let examined =
            ActivityStore::examined_revision(&home, home.root(), "t3:src1", "inc1", "s1")
                .unwrap()
                .unwrap();
        assert_eq!(examined.execution_revision, "rev-1");
        assert_eq!(examined.facts, ExaminedFacts::Retained);
    }

    #[test]
    fn hot_store_times_out_within_bounded_window_and_uses_normal_sync() {
        let (_dir, home) = test_home();
        {
            let db = ActivityStore::open_hot(&home).unwrap();
            let sync: i64 = db
                .conn()
                .pragma_query_value(None, "synchronous", |r| r.get(0))
                .unwrap();
            // SQLite PRAGMA synchronous: 0 = OFF, 1 = NORMAL, 2 = FULL.
            assert_eq!(sync, 1, "hot_store must set PRAGMA synchronous = NORMAL");
        }

        let _held = LockGuard::acquire(&home.activity_lock_file(), Duration::from_secs(1)).unwrap();
        let start = Instant::now();
        let err = ActivityStore::open_hot(&home).unwrap_err();
        let elapsed = start.elapsed();
        assert!(
            matches!(err, StoreError::Lock(FsError::LockTimeout { .. })),
            "expected lock timeout, got {err:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "hot_store waited {elapsed:?}, expected bounded ~250ms timeout"
        );
    }

    #[test]
    fn activity_store_refuses_newer_older_and_behind_versions_without_mutating() {
        let (_dir, home) = test_home();
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let db_file = home.activity_db_file();
        {
            let conn = Connection::open(&db_file).unwrap();
            conn.pragma_update(None, "user_version", 99_u32).unwrap();
        }
        let before = std::fs::read(&db_file).unwrap();
        let err = ActivityStore::open_hot(&home).unwrap_err();
        assert!(
            matches!(
                err,
                StoreError::Newer {
                    found: 99,
                    known: 1,
                    ..
                }
            ),
            "{err:?}"
        );
        assert_eq!(std::fs::read(&db_file).unwrap(), before);

        // Verify Older and Behind with synthetic v2/v3 schemas on the same file.
        let v3_schema = Schema {
            baseline: Schema::baseline(2),
            create: "CREATE TABLE t (id INTEGER PRIMARY KEY);",
            migrations: &[instrukt_core::state_db::Migration::Sql(
                "CREATE TABLE t2 (id INTEGER PRIMARY KEY);",
            )],
        };
        let v3_store = Store {
            name: "synthetic activity",
            file: db_file.clone(),
            lock: StoreLock::Exclusive(home.activity_lock_file(), HOT_TIMEOUT),
            schema: v3_schema,
        };
        {
            let conn = Connection::open(&db_file).unwrap();
            conn.pragma_update(None, "user_version", 1_u32).unwrap();
        }
        let older = StoreDb::open(&v3_store).unwrap_err();
        assert!(
            matches!(
                older,
                StoreError::Older {
                    found: 1,
                    baseline: 2,
                    ..
                }
            ),
            "{older:?}"
        );

        {
            let conn = Connection::open(&db_file).unwrap();
            conn.pragma_update(None, "user_version", 2_u32).unwrap();
        }
        let behind = StoreDb::open(&v3_store).unwrap_err();
        assert!(
            matches!(
                behind,
                StoreError::Behind {
                    found: 2,
                    known: 3,
                    ..
                }
            ),
            "{behind:?}"
        );
    }
}
