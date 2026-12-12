//! One-time forward consolidation of retired satellite review stores
//! (`state/review.db`, `state/review-publication.db`,
//! `state/review-observation.db`, `state/requested-review.db`, their sidecars,
//! and their four `.lock` files) into `state/instrukt.db` during
//! `instrukt install` / `instrukt backup restore`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{self, Connection, OpenFlags, Transaction, params};
use instrukt_core::state_db::{self, Store, StoreDb, StoreError};

use instrukt_runner::installation::{
    BackupStep, BackupTargets, MigrationError, MigrationFindings, MigrationParticipant,
};

/// Review evidence can predate the state database itself.
pub fn review_migration(home: &Home) -> Result<Box<dyn MigrationParticipant>, MigrationError> {
    Ok(Box::new(LegacyReviewFiles::detect(home)?))
}

impl MigrationParticipant for LegacyReviewFiles {
    fn has_live_work(&self) -> bool {
        !self.is_empty()
    }

    fn pending_findings(&self, report: &mut MigrationFindings<'_>) {
        for (name, path) in &self.dbs {
            report.finding(
                format!("{name} ({})", path.display()),
                "retired review store awaiting consolidation into state/instrukt.db; run `instrukt install` to back it up, import its evidence, and remove it",
            );
        }
        for path in self.sidecars.iter().chain(self.locks.iter()) {
            report.finding(
                format!("legacy review artifact ({})", path.display()),
                "retired review file awaiting cleanup; run `instrukt install` to remove it",
            );
        }
    }

    fn backup_targets(&self, targets: &mut BackupTargets) {
        targets.databases.extend(self.dbs.iter().cloned());
    }

    fn migrate(&self, home: &Home, completed: &mut Vec<String>) -> Result<(), MigrationError> {
        if self.has_live_work() {
            completed.push(consolidate(home, self)?);
        }
        Ok(())
    }
}

/// Legacy satellite review stores and locks retired into `state/instrukt.db`.
const LEGACY_REVIEW_DBS: &[(&str, &str)] = &[
    ("the legacy review evidence store", "review.db"),
    (
        "the legacy review publication store",
        "review-publication.db",
    ),
    (
        "the legacy pull-request observation store",
        "review-observation.db",
    ),
    ("the legacy requested-review store", "requested-review.db"),
];

const LEGACY_REVIEW_LOCKS: &[&str] = &[
    "review.lock",
    "review-publication.lock",
    "review-observation.lock",
    "requested-review.lock",
];

const SQLITE_SIDECARS: &[&str] = &["-wal", "-shm", "-journal"];

/// Legacy satellite review files present under `state/`.
#[derive(Debug, Default)]
struct LegacyReviewFiles {
    dbs: Vec<(&'static str, PathBuf)>,
    sidecars: Vec<PathBuf>,
    locks: Vec<PathBuf>,
}

impl LegacyReviewFiles {
    fn is_empty(&self) -> bool {
        self.dbs.is_empty() && self.sidecars.is_empty() && self.locks.is_empty()
    }

    /// Inspects `home.state_dir()` read-only for any retired review store,
    /// sidecar, or lock file, refusing symbolic links.
    fn detect(home: &Home) -> Result<Self, StoreError> {
        let state = home.state_dir();
        let mut found = Self::default();
        for &(name, filename) in LEGACY_REVIEW_DBS {
            let path = state.join(filename);
            state_db::refuse_link(name, &path)?;
            if std::fs::symlink_metadata(&path).is_ok() {
                found.dbs.push((name, path));
            }
            for suffix in SQLITE_SIDECARS {
                let sidecar = state.join(format!("{filename}{suffix}"));
                state_db::refuse_link(name, &sidecar)?;
                if std::fs::symlink_metadata(&sidecar).is_ok() {
                    found.sidecars.push(sidecar);
                }
            }
        }
        for &filename in LEGACY_REVIEW_LOCKS {
            let path = state.join(filename);
            state_db::refuse_link("a legacy review lock", &path)?;
            if std::fs::symlink_metadata(&path).is_ok() {
                found.locks.push(path);
            }
        }
        Ok(found)
    }

    fn all_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for (_, db) in &self.dbs {
            paths.push(db.clone());
            for suffix in SQLITE_SIDECARS {
                if let Some(name) = db.file_name().and_then(|n| n.to_str())
                    && let Some(parent) = db.parent()
                {
                    paths.push(parent.join(format!("{name}{suffix}")));
                }
            }
        }
        paths.extend(self.sidecars.iter().cloned());
        paths.extend(self.locks.iter().cloned());
        paths
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ConsolidationCounts {
    settlements: usize,
    exemptions: usize,
    derived: usize,
}

fn import_legacy_stores(
    state_store: &Store,
    review_rows: Option<&LegacyReviewData>,
    publication_rows: Option<&[LegacyDerived]>,
) -> Result<ConsolidationCounts, StoreError> {
    let mut counts = ConsolidationCounts::default();
    if review_rows.is_none() && publication_rows.is_none() {
        return Ok(counts);
    }
    let mut db = StoreDb::open_migrating(state_store)?;
    db.write::<_, StoreError>(|tx| {
        let mut derived_keys = HashSet::new();
        if let Some(review) = review_rows {
            let (s, e) = import_review_rows(tx, review, &mut derived_keys).map_err(|source| {
                StoreError::Sqlite {
                    store: state_store.name,
                    path: state_store.file.clone(),
                    source,
                }
            })?;
            counts.settlements += s;
            counts.exemptions += e;
        }
        if let Some(derived) = publication_rows {
            import_derived_rows(tx, derived, &mut derived_keys).map_err(|source| {
                StoreError::Sqlite {
                    store: state_store.name,
                    path: state_store.file.clone(),
                    source,
                }
            })?;
        }
        counts.derived = derived_keys.len();
        Ok(())
    })?;
    Ok(counts)
}

/// Imports authoritative review evidence from legacy `state/review.db` and
/// `state/review-publication.db` into `state/instrukt.db` in one atomic
/// transaction, then unlinks all four retired review stores, sidecars, and
/// lock files.
fn consolidate(home: &Home, legacy: &LegacyReviewFiles) -> Result<String, MigrationError> {
    let review_db_path = home.state_dir().join("review.db");
    let publication_db_path = home.state_dir().join("review-publication.db");

    let review_rows = if std::fs::symlink_metadata(&review_db_path).is_ok() {
        Some(read_legacy_review_db(&review_db_path)?)
    } else {
        None
    };
    let publication_rows = if std::fs::symlink_metadata(&publication_db_path).is_ok() {
        Some(read_legacy_publication_db(&publication_db_path)?)
    } else {
        None
    };

    let state_store = Store::state(home);
    let counts = import_legacy_stores(
        &state_store,
        review_rows.as_ref(),
        publication_rows.as_deref(),
    )?;

    // Only unlink legacy files after the consolidation transaction has committed.
    for path in legacy.all_paths() {
        match fsx::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(MigrationError::BackupIo {
                    step: BackupStep::Inspect,
                    path,
                    source,
                });
            }
        }
    }

    tracing::info!(
        event = "legacy_review_stores_consolidated",
        settlements = counts.settlements,
        exemptions = counts.exemptions,
        derived = counts.derived,
        "consolidated legacy review stores into state/instrukt.db and removed retired files"
    );
    Ok(format!(
        "consolidated legacy review stores into {} ({} settlements, {} exemptions, {} derived approvals) and removed retired files",
        state_store.file.display(),
        counts.settlements,
        counts.exemptions,
        counts.derived
    ))
}

struct LegacySettlement {
    old_id: i64,
    project: String,
    commit_id: String,
    standing: String,
    cause: Option<String>,
    changed_at: String,
}

struct LegacyVersion {
    old_settlement: i64,
    number: i64,
    verdict: String,
    name: String,
    report: String,
    reviewer: String,
    entered_by: Option<String>,
    base: String,
    base_on_canonical: i64,
    request: Option<i64>,
    unattributed: String,
    moment: String,
    recorded_at: String,
    recorded_on: String,
}

struct LegacyExemption {
    project: String,
    commit_id: String,
    basis: String,
    declared_by: Option<String>,
    names_session: i64,
    recorded_at: String,
    recorded_on: String,
}

struct LegacyDerived {
    project: String,
    candidate: String,
    canonical: String,
    coverage: String,
    name: String,
    moment: String,
    recorded_at: String,
    withdrawn_at: Option<String>,
    uncovered: Option<String>,
    imported: i64,
}

struct LegacyReviewData {
    settlements: Vec<LegacySettlement>,
    versions: Vec<LegacyVersion>,
    exemptions: Vec<LegacyExemption>,
    imported_approvals: Vec<LegacyDerived>,
}

fn open_legacy_readonly(store_name: &'static str, path: &Path) -> Result<Connection, StoreError> {
    state_db::refuse_link(store_name, path)?;
    for suffix in SQLITE_SIDECARS {
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && let Some(parent) = path.parent()
        {
            state_db::refuse_link(store_name, &parent.join(format!("{name}{suffix}")))?;
        }
    }
    let conn = fsx::open_database(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|source| {
        StoreError::Sqlite {
            store: store_name,
            path: path.to_path_buf(),
            source,
        }
    })?;
    conn.pragma_update(None, "query_only", true)
        .map_err(|source| StoreError::Sqlite {
            store: store_name,
            path: path.to_path_buf(),
            source,
        })?;
    Ok(conn)
}

fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |r| r.get(0),
    )
}

fn read_legacy_review_db(path: &Path) -> Result<LegacyReviewData, StoreError> {
    const NAME: &str = "the legacy review evidence store";
    let conn = open_legacy_readonly(NAME, path)?;
    let sql = |source| StoreError::Sqlite {
        store: NAME,
        path: path.to_path_buf(),
        source,
    };

    let settlements = if table_exists(&conn, "settlements").map_err(sql)? {
        let mut stmt = conn
            .prepare(
                "SELECT id, project, head, standing, cause, changed_at FROM settlements ORDER BY id",
            )
            .map_err(sql)?;
        stmt.query_map([], |row| {
            Ok(LegacySettlement {
                old_id: row.get(0)?,
                project: row.get(1)?,
                commit_id: row.get(2)?,
                standing: row.get(3)?,
                cause: row.get(4)?,
                changed_at: row.get(5)?,
            })
        })
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?
    } else {
        Vec::new()
    };

    let versions = if table_exists(&conn, "versions").map_err(sql)? {
        let mut stmt = conn
            .prepare(
                "SELECT settlement, number, verdict, name, report, reviewer, entered_by, base,
                        base_on_canonical, request, unattributed, moment, recorded_at, recorded_on
                 FROM versions ORDER BY settlement, number",
            )
            .map_err(sql)?;
        stmt.query_map([], |row| {
            Ok(LegacyVersion {
                old_settlement: row.get(0)?,
                number: row.get(1)?,
                verdict: row.get(2)?,
                name: row.get(3)?,
                report: row.get(4)?,
                reviewer: row.get(5)?,
                entered_by: row.get(6)?,
                base: row.get(7)?,
                base_on_canonical: row.get(8)?,
                request: row.get(9)?,
                unattributed: row.get(10)?,
                moment: row.get(11)?,
                recorded_at: row.get(12)?,
                recorded_on: row.get(13)?,
            })
        })
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?
    } else {
        Vec::new()
    };

    let exemptions = if table_exists(&conn, "exemptions").map_err(sql)? {
        let mut stmt = conn
            .prepare(
                "SELECT project, commit_id, basis, declared_by, names_session, recorded_at, recorded_on
                 FROM exemptions",
            )
            .map_err(sql)?;
        stmt.query_map([], |row| {
            Ok(LegacyExemption {
                project: row.get(0)?,
                commit_id: row.get(1)?,
                basis: row.get(2)?,
                declared_by: row.get(3)?,
                names_session: row.get(4)?,
                recorded_at: row.get(5)?,
                recorded_on: row.get(6)?,
            })
        })
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?
    } else {
        Vec::new()
    };

    let imported_approvals = if table_exists(&conn, "imported_approvals").map_err(sql)? {
        let mut stmt = conn
            .prepare(
                "SELECT project, candidate, canonical, coverage, name, moment, imported_at
                 FROM imported_approvals",
            )
            .map_err(sql)?;
        stmt.query_map([], |row| {
            Ok(LegacyDerived {
                project: row.get(0)?,
                candidate: row.get(1)?,
                canonical: row.get(2)?,
                coverage: row.get(3)?,
                name: row.get(4)?,
                moment: row.get(5)?,
                recorded_at: row.get(6)?,
                withdrawn_at: None,
                uncovered: None,
                imported: 1,
            })
        })
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?
    } else {
        Vec::new()
    };

    Ok(LegacyReviewData {
        settlements,
        versions,
        exemptions,
        imported_approvals,
    })
}

fn read_legacy_publication_db(path: &Path) -> Result<Vec<LegacyDerived>, StoreError> {
    const NAME: &str = "the legacy review publication store";
    let conn = open_legacy_readonly(NAME, path)?;
    let sql = |source| StoreError::Sqlite {
        store: NAME,
        path: path.to_path_buf(),
        source,
    };
    if !table_exists(&conn, "derived").map_err(sql)? {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare(
            "SELECT project, candidate, canonical, coverage, name, moment, recorded_at,
                    withdrawn_at, uncovered, imported
             FROM derived",
        )
        .map_err(sql)?;
    stmt.query_map([], |row| {
        Ok(LegacyDerived {
            project: row.get(0)?,
            candidate: row.get(1)?,
            canonical: row.get(2)?,
            coverage: row.get(3)?,
            name: row.get(4)?,
            moment: row.get(5)?,
            recorded_at: row.get(6)?,
            withdrawn_at: row.get(7)?,
            uncovered: row.get(8)?,
            imported: row.get(9)?,
        })
    })
    .map_err(sql)?
    .collect::<Result<Vec<_>, _>>()
    .map_err(sql)
}

fn import_review_rows<'a>(
    tx: &Transaction<'_>,
    data: &'a LegacyReviewData,
    derived_keys: &mut HashSet<(&'a str, &'a str)>,
) -> rusqlite::Result<(usize, usize)> {
    let mut id_map = BTreeMap::new();
    for s in &data.settlements {
        tx.execute(
            "INSERT INTO review_settlements (project, commit_id, standing, cause, changed_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![s.project, s.commit_id, s.standing, s.cause, s.changed_at],
        )?;
        id_map.insert(s.old_id, tx.last_insert_rowid());
    }
    for v in &data.versions {
        let Some(&settlement_id) = id_map.get(&v.old_settlement) else {
            continue;
        };
        tx.execute(
            "INSERT OR IGNORE INTO review_versions (
                 settlement_id, number, verdict, name, report, reviewer, entered_by, base,
                 base_on_canonical, request, unattributed, moment, recorded_at, recorded_on
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                settlement_id,
                v.number,
                v.verdict,
                v.name,
                v.report,
                v.reviewer,
                v.entered_by,
                v.base,
                v.base_on_canonical,
                v.request,
                v.unattributed,
                v.moment,
                v.recorded_at,
                v.recorded_on
            ],
        )?;
    }
    for ex in &data.exemptions {
        tx.execute(
            "INSERT OR IGNORE INTO review_exemptions (
                 project, commit_id, basis, declared_by, names_session, recorded_at, recorded_on
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                ex.project,
                ex.commit_id,
                ex.basis,
                ex.declared_by,
                ex.names_session,
                ex.recorded_at,
                ex.recorded_on
            ],
        )?;
    }
    import_derived_rows(tx, &data.imported_approvals, derived_keys)?;
    Ok((data.settlements.len(), data.exemptions.len()))
}

fn import_derived_rows<'a>(
    tx: &Transaction<'_>,
    rows: &'a [LegacyDerived],
    derived_keys: &mut HashSet<(&'a str, &'a str)>,
) -> rusqlite::Result<()> {
    for d in rows {
        tx.execute(
            "INSERT INTO review_derived_approvals (
                 project, candidate, canonical, coverage, name, moment, recorded_at,
                 withdrawn_at, uncovered, imported
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (project, candidate) DO UPDATE SET
                 canonical    = excluded.canonical,
                 coverage     = excluded.coverage,
                 name         = excluded.name,
                 moment       = excluded.moment,
                 recorded_at  = excluded.recorded_at,
                 withdrawn_at = COALESCE(excluded.withdrawn_at, review_derived_approvals.withdrawn_at),
                 uncovered    = COALESCE(excluded.uncovered, review_derived_approvals.uncovered),
                 imported     = MAX(review_derived_approvals.imported, excluded.imported)",
            params![
                d.project,
                d.candidate,
                d.canonical,
                d.coverage,
                d.name,
                d.moment,
                d.recorded_at,
                d.withdrawn_at,
                d.uncovered,
                d.imported
            ],
        )?;
        derived_keys.insert((d.project.as_str(), d.candidate.as_str()));
    }
    Ok(())
}
