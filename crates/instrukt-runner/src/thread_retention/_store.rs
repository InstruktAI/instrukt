//! Derived last-pass outcome, separate from history, requests and work.
use super::Report;
use instrukt_core::{
    home::Home,
    state_db::{Schema, Store, StoreDb, StoreLock, rusqlite::OptionalExtension},
};
use serde::Serialize;
use std::time::Duration;

const LAST_PASS_QUERY: &str = "SELECT report FROM last_pass WHERE id=1";

const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: "CREATE TABLE last_pass(id INTEGER PRIMARY KEY CHECK(id=1),report TEXT NOT NULL);",
    migrations: &[],
};

fn descriptor(home: &Home) -> Store {
    Store {
        name: "the thread-retention store",
        file: home.thread_retention_db_file(),
        lock: StoreLock::Exclusive(home.thread_retention_lock_file(), Duration::from_secs(2)),
        schema: SCHEMA,
    }
}

pub(super) struct PassStore {
    db: StoreDb,
}
impl PassStore {
    pub fn open(home: &Home) -> Result<Self, super::RetentionError> {
        Ok(Self {
            db: StoreDb::open(&descriptor(home))?,
        })
    }
    pub fn previous(&self) -> Result<Option<Report>, super::RetentionError> {
        let raw: Option<String> = self
            .db
            .conn()
            .query_row(LAST_PASS_QUERY, [], |row| row.get(0))
            .optional()?;
        raw.map(|raw| serde_json::from_str(&raw))
            .transpose()
            .map_err(Into::into)
    }
    pub fn publish(&mut self, report: &Report) -> Result<(), super::RetentionError> {
        self.db.write(|tx| -> Result<(), super::RetentionError> {
            tx.execute("INSERT INTO last_pass VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET report=excluded.report", [serde_json::to_string(report)?])?;
            Ok(())
        })
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Retained {
    pub last_pass: Option<Report>,
}

pub(super) fn read(home: &Home) -> Result<Retained, super::RetentionError> {
    let file = home.thread_retention_db_file();
    let mut bytes = 0_u64;
    for suffix in ["", "-wal", "-journal"] {
        let mut path = file.as_os_str().to_os_string();
        path.push(suffix);
        match std::fs::symlink_metadata(std::path::PathBuf::from(path)) {
            Ok(metadata) => bytes = bytes.saturating_add(metadata.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(super::RetentionError::Io(error)),
        }
    }
    if bytes > 64 * 1024 * 1024 {
        return Err(super::RetentionError::Budget);
    }
    let Some(db) = instrukt_core::state_db::inspect_file(&file)? else {
        return Ok(Retained::default());
    };
    let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != descriptor(home).version() {
        return Err(super::RetentionError::StorageShape);
    }
    let report: Option<String> = db.query_row(LAST_PASS_QUERY, [], |r| r.get(0)).optional()?;
    Ok(Retained {
        last_pass: report
            .map(|report| serde_json::from_str(&report))
            .transpose()?,
    })
}
