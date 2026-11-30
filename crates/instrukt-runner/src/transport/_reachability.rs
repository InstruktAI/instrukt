//! Dedicated background SQLite store for per-Redis last observed reachability
//! ([`Home::redis_reachability_db_file`] under
//! [`Home::redis_reachability_lock_file`]; `project/instrukt/spec/domain/runner`,
//! "Runner background state").

use std::path::Path;

use std::time::Duration;

use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::Connection;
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
