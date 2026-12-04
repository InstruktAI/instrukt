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

pub(crate) fn store(home: &Home) -> Store {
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
            db: StoreDb::open(&store(home))?,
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
    let Some(db) = store(home).read(instrukt_core::home::StoreAccess::Snapshot)? else {
        return Ok(Retained::default());
    };
    let report: Option<String> = db.query_row(LAST_PASS_QUERY, [], |r| r.get(0)).optional()?;
    Ok(Retained {
        last_pass: report
            .map(|report| serde_json::from_str(&report))
            .transpose()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread_retention::RetentionError;
    use instrukt_core::state_db::StoreError;

    #[test]
    fn snapshot_read_refuses_newer_rollback_pending_and_symlink_with_typed_store_errors() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let file = home.thread_retention_db_file();
        instrukt_core::state_db::rusqlite::Connection::open(&file)
            .unwrap()
            .pragma_update(None, "user_version", 2)
            .unwrap();
        assert!(matches!(
            read(&home),
            Err(RetentionError::Store(StoreError::Newer {
                found: 2,
                known: 1,
                ..
            }))
        ));
        let (seed_dir, dir2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (seed, home2) = (
            Home::at_user_home(seed_dir.path().to_path_buf()),
            Home::at_user_home(dir2.path().to_path_buf()),
        );
        std::fs::create_dir_all(home2.state_dir()).unwrap();
        drop(PassStore::open(&seed).unwrap());
        let file2 = home2.thread_retention_db_file();
        std::fs::copy(seed.thread_retention_db_file(), &file2).unwrap();
        let journal = file2.with_file_name("thread-retention.db-journal");
        std::fs::write(&journal, vec![0xd9u8; 512]).unwrap();
        assert!(matches!(
            read(&home2),
            Err(RetentionError::Store(StoreError::RollbackPending { .. }))
        ));
        std::fs::remove_file(&journal).unwrap();
        let target = home2.state_dir().join("other.db");
        std::fs::rename(&file2, &target).unwrap();
        std::os::unix::fs::symlink(&target, &file2).unwrap();
        assert!(matches!(
            read(&home2),
            Err(RetentionError::Store(StoreError::Symlink { .. }))
        ));
    }
}
