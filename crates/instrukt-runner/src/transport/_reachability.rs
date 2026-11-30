//! Dedicated background SQLite store for per-Redis last observed reachability
//! ([`Home::redis_reachability_db_file`] under
//! [`Home::redis_reachability_lock_file`]; `project/instrukt/spec/domain/runner`,
//! "Runner background state").

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, params};
use instrukt_core::state_db::{Read, Schema, StateDbError, Store, StoreDb, StoreLock};

use crate::state::{self, StateError};

/// Bounded wait for [`Home::redis_reachability_lock_file`].
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

const V1: &str = r#"
CREATE TABLE redis_reachability (
    source TEXT PRIMARY KEY,
    reachable INTEGER NOT NULL
);
CREATE TABLE reachability_move (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    done INTEGER NOT NULL
);
"#;

const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: V1,
    migrations: &[],
};

fn store(home: &Home) -> Store {
    Store {
        name: "the Redis reachability store",
        file: home.redis_reachability_db_file(),
        lock: StoreLock::Exclusive(home.redis_reachability_lock_file(), LOCK_TIMEOUT),
        schema: SCHEMA,
    }
}

fn read_source(conn: &Connection, path: &Path, source: &str) -> Result<Option<bool>, StateError> {
    conn.query_row(
        "SELECT reachable FROM redis_reachability WHERE source = ?1",
        [source],
        |row| row.get(0),
    )
    .optional()
    .map_err(state::sql(path))
}

fn all_sources(conn: &Connection, path: &Path) -> Result<Vec<String>, StateError> {
    let mut statement = conn
        .prepare("SELECT source FROM redis_reachability")
        .map_err(state::sql(path))?;
    let rows = statement
        .query_map([], |row| row.get(0))
        .map_err(state::sql(path))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(state::sql(path))
}

/// Records `source`'s latest reachability observation for a background writer.
/// Steady-state observations perform a lock-free read and write nothing;
/// transitions acquire `in_process` and [`Home::redis_reachability_lock_file`],
/// re-check under the lock, persist the new state, and emit one transition log.
pub(crate) fn record(home: &Home, source: &str, reachable: bool, in_process: &Mutex<()>) {
    if home.is_state_read_only() {
        return;
    }
    if let Ok(Some(Read::Current(conn))) = store(home).read(false) {
        let path = home.redis_reachability_db_file();
        if read_source(&conn, &path, source).ok().flatten() == Some(reachable) {
            return;
        }
    }
    let _guard = in_process.lock().unwrap_or_else(PoisonError::into_inner);
    let result: Result<(), StateError> = (|| {
        let mut db = StoreDb::open(&store(home)).map_err(StateDbError::from)?;
        if read_source(db.conn(), db.path(), source)? == Some(reachable) {
            return Ok(());
        }
        db.write(|tx| {
            let path = state::db_path(tx);
            tx.execute(
                "INSERT INTO redis_reachability(source, reachable) VALUES (?1, ?2) ON CONFLICT(source) DO UPDATE SET reachable = excluded.reachable",
                params![source, reachable],
            )
            .map_err(state::sql(&path))?;
            Ok::<_, StateError>(())
        })?;
        if reachable {
            tracing::info!(event = "redis_reachable", source = %source);
        } else {
            tracing::warn!(event = "redis_unreachable", source = %source);
        }
        Ok(())
    })();
    if let Err(error) = result {
        tracing::warn!(event = "redis_reachability_not_recorded", error = %error);
    }
}

/// Prunes rows for logical Redis endpoints no longer present in `active_sources`
/// while preserving transition state for every active endpoint. Lock-free no-op
/// when read-only, when the store does not exist yet, or when no obsolete row
/// is present.
pub(crate) fn retire_unconfigured(home: &Home, active_sources: &[&str]) -> Result<(), StateError> {
    if home.is_state_read_only() {
        return Ok(());
    }
    let Some(Read::Current(conn)) = store(home).read(false).map_err(StateDbError::from)? else {
        return Ok(());
    };
    let path = home.redis_reachability_db_file();
    let stored = all_sources(&conn, &path)?;
    if stored
        .iter()
        .all(|source| active_sources.contains(&source.as_str()))
    {
        return Ok(());
    }
    drop(conn);
    let mut db = StoreDb::open(&store(home)).map_err(StateDbError::from)?;
    db.write(|tx| {
        let path = state::db_path(tx);
        let current = all_sources(tx, &path)?;
        for source in current {
            if !active_sources.contains(&source.as_str()) {
                tx.execute(
                    "DELETE FROM redis_reachability WHERE source = ?1",
                    [&source],
                )
                .map_err(state::sql(&path))?;
            }
        }
        Ok::<_, StateError>(())
    })
}
