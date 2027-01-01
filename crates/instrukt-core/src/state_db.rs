//! The state database `~/.instrukt/state/instrukt.db`
//! (`project/instrukt/spec/feature/work/state-database`): one SQLite file in
//! WAL journal mode holding the local work record and the runner's state.
//! Retained history is not here: it lives in the runner's history store.
//!
//! instrukt is its only writer. Every write runs while the process holds
//! the per-computer writer lock `~/.instrukt/state/writer.lock`; SQLite's
//! own locking is not the serialization contract. Opening for writing
//! creates an absent database and brings it to the current version in one
//! transaction. A database older than this build is refused for reading and
//! writing with the `instrukt install` door; only the upgrade boundary
//! applies its pending migrations, each in its own transaction that also
//! sets `PRAGMA user_version`. Caller resolution alone reads older state as
//! found. A database below the baseline, or newer than this build knows, is
//! refused.
//!
//! The work context owns the file, its migrations and the work tables; the
//! runner context owns the runner tables. Both reach the file through this
//! module, which sits in core because both depend on core.
//!
//! The machinery is described by [`Store`] — file, lock, schema and the
//! name its errors use — so another context's store reuses the same opening,
//! protection, WAL, migration, refusal and snapshot reading; [`StateDb`] and
//! [`StateRead`] are the state database's users of it.

mod _backup;
mod _crypto;
mod _schema;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

pub use _backup::{integrity_check, online_backup, quick_check};
pub use _crypto::{
    CredentialAad, CredentialInventory, ENVELOPE_PREFIX, STATE_KEY_SECRET, StateCredentialKey,
    StoredCredentialKind, classify_stored_credential, encrypt_stored_credentials_in_backup,
    inspect_stored_credentials,
};
pub use _schema::{Migration, Schema};
pub use rusqlite;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

use crate::fsx::{FsError, LockGuard};
use crate::home::{Home, StoreAccess};

/// How long a writer waits for another instrukt process holding the
/// writer lock.
const LOCK_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a statement waits on SQLite's own lock, which only another
/// tool or a crashed writer's recovery holds.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// The name the state database's errors use.
const STATE_DATABASE: &str = "the state database";

/// The schema version this build writes.
pub fn schema_version() -> u32 {
    _schema::SCHEMA.version()
}

/// The state database could not be opened, migrated, read or written.
#[derive(Debug)]
pub enum StateDbError {
    Sqlite {
        path: PathBuf,
        source: rusqlite::Error,
    },
    Newer {
        path: PathBuf,
        found: u32,
        known: u32,
    },
    Older {
        path: PathBuf,
        found: u32,
        baseline: u32,
    },
    Behind {
        path: PathBuf,
        found: u32,
        known: u32,
    },
    Symlink {
        path: PathBuf,
    },
    Lock(FsError),
    Invalid {
        path: PathBuf,
        message: String,
    },
}

impl std::fmt::Display for StateDbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite { path, source } => {
                write!(
                    f,
                    "the state database at {} failed: {source}",
                    path.display()
                )
            }
            Self::Newer { path, found, known } => write!(
                f,
                "the state database at {} is at schema version {found}, newer than the {known} this instrukt knows; upgrade with `{}`",
                path.display(),
                crate::INSTALLER_COMMAND
            ),
            Self::Older {
                path,
                found,
                baseline,
            } => write!(
                f,
                "the state database at {} is at schema version {found}, older than the {baseline} this instrukt can bring forward; upgrade through the pre-rebase bridging release documented in UPGRADING.md or reinstall",
                path.display()
            ),
            Self::Behind { path, found, known } => write!(
                f,
                "the state database at {} is at schema version {found}, older than the {known} this instrukt requires; migrate it with `instrukt install`",
                path.display()
            ),
            Self::Symlink { path } => write!(
                f,
                "{} is a symbolic link; link the instrukt home or state/ directory instead",
                path.display()
            ),
            Self::Lock(err) => std::fmt::Display::fmt(err, f),
            Self::Invalid { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for StateDbError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite { source, .. } => Some(source),
            Self::Newer { .. } | Self::Older { .. } | Self::Behind { .. } => {
                Some(&crate::VERSION_REFUSAL)
            }
            Self::Lock(err) => err.source(),
            Self::Symlink { .. } | Self::Invalid { .. } => None,
        }
    }
}

impl From<FsError> for StateDbError {
    fn from(err: FsError) -> Self {
        Self::Lock(err)
    }
}

impl StateDbError {
    /// Wraps a SQLite failure on the database at `path`.
    pub fn sqlite(path: &Path) -> impl Fn(rusqlite::Error) -> Self + '_ {
        move |source| Self::Sqlite {
            path: path.to_path_buf(),
            source,
        }
    }

    /// A stored value this build cannot read.
    pub fn invalid(path: &Path, message: impl Into<String>) -> Self {
        Self::Invalid {
            path: path.to_path_buf(),
            message: format!(
                "the state database at {} holds a value this build cannot read: {}",
                path.display(),
                message.into()
            ),
        }
    }
}

/// A store described by [`Store`] could not be opened, migrated, read or
/// written. Its text names the store it was raised for.
#[derive(Debug)]
pub enum StoreError {
    Sqlite {
        store: &'static str,
        path: PathBuf,
        source: rusqlite::Error,
    },
    Newer {
        store: &'static str,
        path: PathBuf,
        found: u32,
        known: u32,
    },
    Older {
        store: &'static str,
        path: PathBuf,
        found: u32,
        baseline: u32,
    },
    Behind {
        store: &'static str,
        path: PathBuf,
        found: u32,
        known: u32,
    },
    Symlink {
        path: PathBuf,
    },
    Lock(FsError),
    Invalid {
        store: &'static str,
        path: PathBuf,
        message: String,
    },
    /// A rollback journal an interrupted write left, which only opening
    /// the store through SQLite recovers: a writer, a live read and the
    /// upgrade boundary recover it, and a reader that reads the files itself
    /// refuses it with this door.
    RollbackPending {
        store: &'static str,
        path: PathBuf,
    },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite {
                store,
                path,
                source,
            } => write!(f, "{store} at {} failed: {source}", path.display()),
            Self::Newer {
                store,
                path,
                found,
                known,
            } => write!(
                f,
                "{store} at {} is at schema version {found}, newer than the {known} this instrukt knows; upgrade with `{}`",
                path.display(),
                crate::INSTALLER_COMMAND
            ),
            Self::Older {
                store,
                path,
                found,
                baseline,
            } => write!(
                f,
                "{store} at {} is at schema version {found}, older than the {baseline} this instrukt can bring forward; upgrade through the pre-rebase bridging release documented in UPGRADING.md or reinstall",
                path.display()
            ),
            Self::Behind {
                store,
                path,
                found,
                known,
            } => write!(
                f,
                "{store} at {} is at schema version {found}, older than the {known} this instrukt requires; migrate it with `instrukt install`",
                path.display()
            ),
            Self::Symlink { path } => write!(
                f,
                "{} is a symbolic link; link the instrukt home or state/ directory instead",
                path.display()
            ),
            Self::Lock(err) => std::fmt::Display::fmt(err, f),
            Self::Invalid {
                store,
                path,
                message,
            } => write!(
                f,
                "{store} at {} holds a value this build cannot read: {message}",
                path.display()
            ),
            Self::RollbackPending { store, path } => write!(
                f,
                "{store} at {} holds the rollback journal of an interrupted write; run `instrukt install` to recover it",
                path.display()
            ),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite { source, .. } => Some(source),
            Self::Newer { .. } | Self::Older { .. } | Self::Behind { .. } => {
                Some(&crate::VERSION_REFUSAL)
            }
            Self::Lock(err) => err.source(),
            Self::Symlink { .. } | Self::Invalid { .. } | Self::RollbackPending { .. } => None,
        }
    }
}

impl From<FsError> for StoreError {
    fn from(err: FsError) -> Self {
        Self::Lock(err)
    }
}

impl StoreError {
    fn sqlite<'a>(store: &'static str, path: &'a Path) -> impl Fn(rusqlite::Error) -> Self + 'a {
        move |source| Self::Sqlite {
            store,
            path: path.to_path_buf(),
            source,
        }
    }

    fn invalid(store: &'static str, path: &Path, message: impl Into<String>) -> Self {
        Self::Invalid {
            store,
            path: path.to_path_buf(),
            message: message.into(),
        }
    }
}

impl From<StoreError> for StateDbError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Sqlite { path, source, .. } => Self::Sqlite { path, source },
            StoreError::Newer {
                path, found, known, ..
            } => Self::Newer { path, found, known },
            StoreError::Older {
                path,
                found,
                baseline,
                ..
            } => Self::Older {
                path,
                found,
                baseline,
            },
            StoreError::Behind {
                path, found, known, ..
            } => Self::Behind { path, found, known },
            StoreError::Symlink { path } => Self::Symlink { path },
            StoreError::Lock(error) => Self::Lock(error),
            ref invalid @ (StoreError::Invalid { ref path, .. }
            | StoreError::RollbackPending { ref path, .. }) => Self::Invalid {
                message: invalid.to_string(),
                path: path.clone(),
            },
        }
    }
}

/// One SQLite store reached through this module: its file, how its writers
/// take turns, the schema it ships and the name its errors use.
#[derive(Clone)]
pub struct Store {
    pub name: &'static str,
    pub file: PathBuf,
    pub lock: StoreLock,
    pub schema: Schema,
}

/// How a store's writers take turns.
#[derive(Debug, Clone)]
pub enum StoreLock {
    /// The process-re-entrant lock at this file ([`WriterLock`]): a write
    /// nested in one that already holds it shares the hold. Another process
    /// is waited for at most `LOCK_TIMEOUT`.
    Reentrant(PathBuf),
    /// A plain exclusive lock at this file, owned by the write handle alone
    /// and waited for at most the given time. A second handle waits for the
    /// first one, in this process as in another.
    Exclusive(PathBuf, Duration),
}

/// What an open or read does with a store at or above its baseline and
/// older than this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Behind {
    /// Refuse it, directing to `instrukt install`: every ordinary read and
    /// write.
    Refuse,
    /// Take it as found: caller resolution reads it, the upgrade boundary
    /// migrates it.
    Admit,
}

impl Store {
    /// The state database (`state/instrukt.db` under `state/writer.lock`).
    pub fn state(home: &Home) -> Self {
        Self {
            name: STATE_DATABASE,
            file: home.state_db_file(),
            lock: StoreLock::Reentrant(home.writer_lock_file()),
            schema: _schema::SCHEMA,
        }
    }

    /// The schema version this build writes for the store.
    pub fn version(&self) -> u32 {
        self.schema.version()
    }

    /// Refuses a stored schema version `found` of the file at `path` that
    /// is newer than this build knows or below its baseline, and one older
    /// than this build unless `behind` admits it; `0` is a store not created
    /// yet. The one owner of the version rule for every read, open and
    /// inspection.
    fn admit(&self, path: &Path, found: u32, behind: Behind) -> Result<(), StoreError> {
        let known = self.version();
        if found > known {
            return Err(StoreError::Newer {
                store: self.name,
                path: path.to_path_buf(),
                found,
                known,
            });
        }
        if found != 0 && found < self.schema.baseline.get() {
            return Err(StoreError::Older {
                store: self.name,
                path: path.to_path_buf(),
                found,
                baseline: self.schema.baseline.get(),
            });
        }
        if found != 0 && found < known && behind == Behind::Refuse {
            return Err(StoreError::Behind {
                store: self.name,
                path: path.to_path_buf(),
                found,
                known,
            });
        }
        Ok(())
    }

    /// The migration an existing store owes before this build can use it:
    /// `Some((found, known))` for one at or above its baseline and older than
    /// this build, `None` when it is absent, not created yet or current. A
    /// newer store, or one below its baseline, is refused.
    pub fn pending(&self) -> Result<Option<(u32, u32)>, StoreError> {
        let Some(found) = self.stored_schema()? else {
            return Ok(None);
        };
        self.admit(&self.file, found, Behind::Admit)?;
        let known = self.version();
        Ok((found != 0 && found < known).then_some((found, known)))
    }

    /// The schema version the store's file holds, read without migrating it or
    /// taking its writer lock; `None` when no file exists yet. Uses SQLite's
    /// native read-only open with `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE` and
    /// `PRAGMA query_only = ON`, returning [`StoreError::RollbackPending`] when
    /// an interrupted write left a hot rollback journal.
    pub fn stored_schema(&self) -> Result<Option<u32>, StoreError> {
        let path = &self.file;
        refuse_database_links(self.name, path)?;
        if !path.exists() {
            return Ok(None);
        }
        let (_conn, found) = open_readonly(self.name, path)?;
        Ok(Some(found))
    }

    /// Whether a writer could open and write the store, asked of the file
    /// system with access(2) alone: no descriptor is opened and nothing is
    /// written. An existing store needs its file writable and its folder
    /// writable and searchable, since SQLite keeps its log and shared memory
    /// beside it; a store not created yet needs the nearest existing folder
    /// its first writer creates into.
    pub fn writable(&self) -> bool {
        use rustix::fs::{Access, access};
        let folder = Access::WRITE_OK | Access::EXEC_OK;
        if self.file.exists() {
            let parent = self.file.parent().unwrap_or(Path::new("."));
            return access(&self.file, Access::WRITE_OK).is_ok() && access(parent, folder).is_ok();
        }
        self.file.parent().is_some_and(crate::fsx::dir_writable)
    }

    /// Opens the store for reading without its lock; `None` when absent or
    /// empty. Uses `SQLITE_OPEN_READ_ONLY`, conditional
    /// `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`, and `PRAGMA query_only = ON`, never
    /// migrating. Under [`StoreAccess::ReadOnly`], a hot rollback journal
    /// returns [`StoreError::RollbackPending`]; under
    /// [`StoreAccess::RecoverRollback`], SQLite rolls it back before reopening.
    pub fn read(&self, access: StoreAccess) -> Result<Option<Connection>, StoreError> {
        self.read_with(access, Behind::Refuse)
    }

    /// Opens the store for reading as found: as [`Store::read`], except that
    /// a store older than this build, at or above its baseline, is read as
    /// it stands. Caller resolution reads this way, and only what every
    /// version from the baseline on holds unchanged.
    pub fn read_as_found(&self, access: StoreAccess) -> Result<Option<Connection>, StoreError> {
        self.read_with(access, Behind::Admit)
    }

    fn read_with(
        &self,
        access: StoreAccess,
        behind: Behind,
    ) -> Result<Option<Connection>, StoreError> {
        let path = &self.file;
        refuse_database_links(self.name, path)?;
        if !path.exists() {
            return Ok(None);
        }
        let (conn, found) = match open_readonly(self.name, path) {
            Ok(pair) => pair,
            Err(StoreError::RollbackPending { .. }) if access == StoreAccess::RecoverRollback => {
                open_recover_rollback(self.name, path)?;
                open_readonly(self.name, path)?
            }
            Err(error) => return Err(error),
        };
        if found == 0 {
            return Ok(None);
        }
        self.admit(path, found, behind)?;
        Ok(Some(conn))
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

fn map_readonly_error(store: &'static str, path: &Path, err: rusqlite::Error) -> StoreError {
    if matches!(
        err,
        rusqlite::Error::SqliteFailure(ffi, _)
            if ffi.extended_code.get() == rusqlite::ffi::SQLITE_READONLY_ROLLBACK
    ) {
        return StoreError::RollbackPending {
            store,
            path: path.to_path_buf(),
        };
    }
    StoreError::sqlite(store, path)(err)
}

/// Opens `path` strictly read-only through SQLite without taking `writer.lock`
/// or checkpointing an existing WAL on close, and reads `PRAGMA user_version`.
fn open_readonly(store: &'static str, path: &Path) -> Result<(Connection, u32), StoreError> {
    let map_err = |err| map_readonly_error(store, path, err);
    let found_log = sidecar(path, "-wal").exists();
    let conn = crate::fsx::open_database(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(map_err)?;
    if found_log {
        conn.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .map_err(map_err)?;
    }
    conn.busy_timeout(BUSY_TIMEOUT).map_err(map_err)?;
    conn.pragma_update(None, "query_only", true)
        .map_err(map_err)?;
    let found = conn
        .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
        .map_err(map_err)?;
    Ok((conn, found))
}

/// Narrowly scoped recovery open invoked only when a `RecoverRollback` read
/// encounters `SQLITE_READONLY_ROLLBACK`: opens without creation so SQLite
/// rolls back the interrupted write's hot journal, then closes immediately.
fn open_recover_rollback(store: &'static str, path: &Path) -> Result<(), StoreError> {
    let sql = StoreError::sqlite(store, path);
    let conn = crate::fsx::open_database(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(&sql)?;
    conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .map_err(&sql)?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(&sql)?;
    let _ = stored_version(&conn, store, path)?;
    Ok(())
}

/// The per-computer writer lock. Re-entrant within one process: a write
/// nested in a command that already holds it shares the hold, so nothing
/// in-process ever waits for itself.
#[derive(Debug, Clone)]
pub struct WriterLock {
    _held: Arc<LockGuard>,
}

static HELD: Mutex<Option<HashMap<PathBuf, Weak<LockGuard>>>> = Mutex::new(None);

impl WriterLock {
    /// Takes `home`'s writer lock, waiting a bounded time for another
    /// process holding it.
    pub fn acquire(home: &Home) -> Result<Self, StateDbError> {
        Ok(Self::acquire_file(
            STATE_DATABASE,
            &home.writer_lock_file(),
        )?)
    }

    fn acquire_file(store: &'static str, path: &Path) -> Result<Self, StoreError> {
        refuse_link(store, path)?;
        let mut held = HELD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let map = held.get_or_insert_with(HashMap::new);
        if let Some(guard) = map.get(path).and_then(Weak::upgrade) {
            return Ok(Self { _held: guard });
        }
        let guard = Arc::new(LockGuard::acquire(path, LOCK_TIMEOUT)?);
        map.insert(path.to_path_buf(), Arc::downgrade(&guard));
        Ok(Self { _held: guard })
    }
}

/// The lock a write handle holds for as long as it lives.
#[derive(Debug)]
enum Held {
    Reentrant(#[allow(dead_code, reason = "held only for its lock")] WriterLock),
    Exclusive(#[allow(dead_code, reason = "held only for its lock")] LockGuard),
}

/// SQLite durability mode for a write handle opened via
/// [`StoreDb::open_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMode {
    /// `PRAGMA synchronous = FULL` — the default for durable state writes and
    /// capture batches.
    Full,
    /// `PRAGMA synchronous = NORMAL` — WAL-safe lower-latency commits for hot
    /// append-only activity and session-attribution writes.
    Normal,
}

impl SyncMode {
    fn pragma_value(self) -> &'static str {
        match self {
            Self::Full => "FULL",
            Self::Normal => "NORMAL",
        }
    }
}

/// A store's connection opened for writing, at its current schema version,
/// with the store's lock held for as long as it lives.
#[derive(Debug)]
pub struct StoreDb {
    conn: Connection,
    path: PathBuf,
    store: &'static str,
    _lock: Held,
}

impl StoreDb {
    /// Takes the store's lock and opens its file, creating an absent store at
    /// its current version; an existing store older than this build is
    /// refused with the `instrukt install` door, before its lock is waited
    /// for. A store holding an interrupted write's rollback journal is
    /// opened under its lock instead, which rolls the journal back, and is
    /// refused there.
    pub fn open(store: &Store) -> Result<Self, StoreError> {
        Self::open_with_options(store, SyncMode::Full, BUSY_TIMEOUT)
    }

    /// Takes the store's lock and opens its file with caller-selected SQLite
    /// durability and busy-timeout settings.
    pub fn open_with_options(
        store: &Store,
        sync: SyncMode,
        busy_timeout: Duration,
    ) -> Result<Self, StoreError> {
        Self::open_with(store, Behind::Refuse, sync, busy_timeout)
    }

    /// Takes the store's lock, opens its file and applies every pending
    /// migration: the upgrade boundary's open.
    pub fn open_migrating(store: &Store) -> Result<Self, StoreError> {
        Self::open_with(store, Behind::Admit, SyncMode::Full, BUSY_TIMEOUT)
    }

    fn open_with(
        store: &Store,
        behind: Behind,
        sync: SyncMode,
        busy_timeout: Duration,
    ) -> Result<Self, StoreError> {
        // A store this build refuses is refused before its lock is waited
        // for, which an earlier release's running process may hold, also
        // when this process has already opened it, as caller resolution
        // does; the check under the lock below stays the authority.
        // An interrupted write's journal is rolled back by the open below,
        // which then admits the version under the lock.
        if behind == Behind::Refuse {
            match store.stored_schema() {
                Ok(Some(found)) => store.admit(&store.file, found, behind)?,
                Ok(None) | Err(StoreError::RollbackPending { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        let lock = match &store.lock {
            StoreLock::Reentrant(file) => {
                Held::Reentrant(WriterLock::acquire_file(store.name, file)?)
            }
            StoreLock::Exclusive(file, timeout) => {
                refuse_link(store.name, file)?;
                Held::Exclusive(LockGuard::acquire(file, *timeout)?)
            }
        };
        let path = store.file.clone();
        refuse_database_links(store.name, &path)?;
        if let Some(parent) = path.parent() {
            crate::fsx::create_dir_all(parent).map_err(|source| FsError::Write {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let mut conn = crate::fsx::open_database(&path, OpenFlags::default())
            .map_err(StoreError::sqlite(store.name, &path))?;
        let found = stored_version(&conn, store.name, &path)?;
        store.admit(&path, found, behind)?;
        // SQLite gives the files it keeps beside the database the database's
        // own permissions; protecting the database first protects them too.
        protect(&path)?;
        configure_with(&conn, store.name, &path, sync, busy_timeout)?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(StoreError::sqlite(store.name, &path))?;
        protect(&path)?;
        migrate_store(&mut conn, store, behind)?;
        Ok(Self {
            conn,
            path,
            store: store.name,
            _lock: lock,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Begins one write transaction: everything written through it
    /// commits together or not at all.
    pub fn transaction(&mut self) -> Result<Transaction<'_>, StoreError> {
        self.conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::sqlite(self.store, &self.path))
    }

    /// Runs `change` in one transaction and commits it; an error rolls
    /// everything back.
    pub fn write<T, E: From<StoreError>>(
        &mut self,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let store = self.store;
        let path = self.path.clone();
        let tx = self.transaction()?;
        let value = change(&tx)?;
        tx.commit().map_err(StoreError::sqlite(store, &path))?;
        Ok(value)
    }

    /// Enables SQLite `PRAGMA secure_delete = ON` on this connection so
    /// deleted row content is overwritten with zeros immediately.
    pub fn enable_secure_delete(&mut self) -> Result<(), StoreError> {
        let sql = StoreError::sqlite(self.store, &self.path);
        self.conn
            .pragma_update(None, "secure_delete", "ON")
            .map_err(&sql)?;
        Ok(())
    }

    /// Reclaims the store's free pages under the lock this handle holds: a
    /// rewrite without them (`VACUUM`), then one passive checkpoint. Once
    /// the rewrite has committed no free page remains. The checkpoint
    /// shortens the file unless a reader holds a snapshot from before the
    /// rewrite; it waits for no reader, stopping short of the end of the log
    /// is not a failure, and the log is not truncated.
    pub fn reclaim(&mut self) -> Result<(), StoreError> {
        let sql = StoreError::sqlite(self.store, &self.path);
        self.conn.execute_batch("VACUUM").map_err(&sql)?;
        // (busy, frames in the log, frames checkpointed): a short or busy
        // checkpoint leaves the shortening to SQLite's next one.
        let _: (i64, i64, i64) = self
            .conn
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(&sql)?;
        Ok(())
    }

    /// Reclaims free pages (`VACUUM`) and truncates the WAL file
    /// (`PRAGMA wal_checkpoint(TRUNCATE)`) under the store lock so erased
    /// personal data does not linger in SQLite freelist or WAL pages.
    /// Returns `true` if the WAL checkpoint completed unblocked (`busy == 0`).
    pub fn reclaim_and_truncate(&mut self) -> Result<bool, StoreError> {
        let sql = StoreError::sqlite(self.store, &self.path);
        self.conn.execute_batch("VACUUM").map_err(&sql)?;
        let (busy, _log, _checkpointed): (i64, i64, i64) = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(&sql)?;
        Ok(busy == 0)
    }

    /// Truncates the WAL file (`PRAGMA wal_checkpoint(TRUNCATE)`) without a
    /// full `VACUUM`. Returns `true` when unblocked (`busy == 0`).
    pub fn checkpoint_truncate(&mut self) -> Result<bool, StoreError> {
        let sql = StoreError::sqlite(self.store, &self.path);
        let (busy, _log, _checkpointed): (i64, i64, i64) = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(&sql)?;
        Ok(busy == 0)
    }
}

/// A connection opened for writing, at the current schema version, with the
/// writer lock held for as long as it lives.
#[derive(Debug)]
pub struct StateDb {
    db: StoreDb,
}

impl StateDb {
    /// Takes the writer lock and opens `home`'s database, creating it at
    /// the current version when absent; an older one is refused with the
    /// `instrukt install` door before the lock is waited for.
    pub fn open(home: &Home) -> Result<Self, StateDbError> {
        Ok(Self {
            db: StoreDb::open(&Store::state(home))?,
        })
    }

    pub fn path(&self) -> &Path {
        self.db.path()
    }

    pub fn conn(&self) -> &Connection {
        self.db.conn()
    }

    /// Begins one write transaction: everything written through it
    /// commits together or not at all.
    pub fn transaction(&mut self) -> Result<Transaction<'_>, StateDbError> {
        Ok(self.db.transaction()?)
    }

    /// Runs `change` in one transaction and commits it; an error rolls
    /// everything back.
    pub fn write<T, E: From<StateDbError>>(
        &mut self,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let path = self.path().to_path_buf();
        let tx = self.transaction()?;
        let value = change(&tx)?;
        tx.commit().map_err(StateDbError::sqlite(&path))?;
        Ok(value)
    }
}

/// A reader of the state database without the writer lock. It never
/// migrates: older state is refused, except for caller resolution, which
/// reads it as found.
#[derive(Debug)]
pub struct StateRead {
    conn: Connection,
    path: PathBuf,
}

impl StateRead {
    /// Opens `home`'s database for reading with the store access of `home`'s
    /// opening; `None` when no database (or no schema) exists yet, which is
    /// empty state.
    pub fn open(home: &Home) -> Result<Option<Self>, StateDbError> {
        let store = Store::state(home);
        Ok(store.read(home.opening().store_access())?.map(|conn| Self {
            conn,
            path: store.file,
        }))
    }

    /// Opens `home`'s database as found, for caller resolution
    /// ([`Store::read_as_found`]).
    pub fn open_as_found(home: &Home) -> Result<Option<Self>, StateDbError> {
        let store = Store::state(home);
        Ok(store
            .read_as_found(home.opening().store_access())?
            .map(|conn| Self {
                conn,
                path: store.file,
            }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// Makes the database and the files SQLite keeps beside it readable and
/// writable by their owner only.
fn protect(path: &Path) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut files = vec![path.to_path_buf()];
    for side in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(side);
        files.push(PathBuf::from(name));
    }
    for file in files {
        match crate::fsx::set_permissions(&file, std::fs::Permissions::from_mode(0o600)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(FsError::Write { path: file, source }.into()),
        }
    }
    Ok(())
}

fn configure_with(
    conn: &Connection,
    store: &'static str,
    path: &Path,
    sync: SyncMode,
    busy_timeout: Duration,
) -> Result<(), StoreError> {
    let sql = StoreError::sqlite(store, path);
    conn.busy_timeout(busy_timeout).map_err(&sql)?;
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(&sql)?;
    conn.pragma_update(None, "synchronous", sync.pragma_value())
        .map_err(&sql)?;
    Ok(())
}

fn stored_version(conn: &Connection, store: &'static str, path: &Path) -> Result<u32, StoreError> {
    conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
        .map_err(StoreError::sqlite(store, path))
}

/// Creates a store not created yet at its baseline and brings it to the
/// current version in one transaction, so a reader finds it either empty or
/// current; or, when `behind` admits an older store, applies each of `store`'s
/// migrations past the stored version, each in its own transaction that sets
/// `user_version` too. Each change is recorded.
fn migrate_store(conn: &mut Connection, store: &Store, behind: Behind) -> Result<(), StoreError> {
    let path = &store.file;
    let sql = StoreError::sqlite(store.name, path);
    let found = stored_version(conn, store.name, path)?;
    store.admit(path, found, behind)?;
    let baseline = store.schema.baseline.get();
    let create = (found == 0).then_some((baseline, Migration::Sql(store.schema.create)));
    let later: Vec<(u32, &Migration)> = store
        .schema
        .migrations
        .iter()
        .enumerate()
        .skip(found.saturating_sub(baseline) as usize)
        .map(|(index, migration)| (baseline + index as u32 + 1, migration))
        .collect();
    let steps: Vec<(u32, &Migration)> = create
        .iter()
        .map(|(version, migration)| (*version, migration))
        .chain(later)
        .collect();
    let batches: Vec<&[(u32, &Migration)]> = if found == 0 {
        vec![steps.as_slice()]
    } else {
        steps.chunks(1).collect()
    };
    for batch in batches.into_iter().filter(|batch| !batch.is_empty()) {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(&sql)?;
        for (_, migration) in batch {
            match migration {
                Migration::Sql(script) => tx.execute_batch(script),
                Migration::Step(step) => step(&tx),
            }
            .map_err(&sql)?;
        }
        let version = batch[batch.len() - 1].0;
        tx.pragma_update(None, "user_version", version)
            .map_err(&sql)?;
        tx.commit().map_err(&sql)?;
        tracing::info!(
            event = "state_db_migrated",
            store = store.name,
            path = %path.display(),
            version,
            "a store moved to a new schema version"
        );
    }
    Ok(())
}

/// The state database's stored schema version, for its migration tests.
#[cfg(test)]
fn user_version(conn: &Connection, path: &Path) -> Result<u32, StateDbError> {
    Ok(stored_version(conn, STATE_DATABASE, path)?)
}

/// Applies the state database's pending migrations, for its migration tests.
#[cfg(test)]
fn migrate(conn: &mut Connection, path: &Path) -> Result<(), StateDbError> {
    let store = Store {
        file: path.to_path_buf(),
        ..Store::state(&Home::at_user_home(PathBuf::from("/")))
    };
    Ok(migrate_store(conn, &store, Behind::Admit)?)
}

/// Inspect an existing SQLite store strictly read-only through SQLite
/// (`SQLITE_OPEN_READ_ONLY`, `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`, `query_only`).
pub fn inspect_file(path: &Path) -> Result<Option<Connection>, StateDbError> {
    refuse_database_links(STATE_DATABASE, path)?;
    if !path.exists() {
        return Ok(None);
    }
    let (conn, _) = open_readonly(STATE_DATABASE, path)?;
    Ok(Some(conn))
}

fn refuse_database_links(store: &'static str, path: &Path) -> Result<(), StoreError> {
    refuse_link(store, path)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        refuse_link(store, &sidecar(path, suffix))?;
    }
    Ok(())
}

/// Refuses a symbolic link at `path`, a file of `store`: a link would put
/// one store, or one lock, under two lock domains. A missing file is fine.
pub fn refuse_link(store: &'static str, path: &Path) -> Result<(), StoreError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(StoreError::Symlink { path: path.into() }),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(StoreError::invalid(store, path, error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::OptionalExtension;

    use super::*;

    /// A database as the build of schema `version` left it.
    fn at_version(version: u32) -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(_schema::SCHEMA.create).unwrap();
        let baseline = _schema::SCHEMA.baseline.get();
        for (step, reached) in _schema::SCHEMA
            .migrations
            .iter()
            .zip(baseline + 1..=version)
        {
            let tx = conn.transaction().unwrap();
            match step {
                Migration::Sql(sql) => tx.execute_batch(sql).unwrap(),
                Migration::Step(run) => run(&tx).unwrap(),
            }
            tx.pragma_update(None, "user_version", reached).unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(user_version(&conn, Path::new(":memory:")).unwrap(), version);
        conn
    }

    #[test]
    fn the_baseline_creates_an_empty_database_at_the_current_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );
    }

    #[test]
    fn a_database_below_the_baseline_is_refused() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", _schema::SCHEMA.baseline.get() - 1)
            .unwrap();
        let refused = migrate(&mut conn, Path::new(":memory:"));
        assert!(matches!(refused, Err(StateDbError::Older { .. })));
    }

    /// A database at version 46, with `rows` written into it.
    #[test]
    fn a_database_newer_than_this_build_is_refused() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", schema_version() + 1)
            .unwrap();
        let refused = migrate(&mut conn, Path::new(":memory:"));
        assert!(matches!(refused, Err(StateDbError::Newer { .. })));
    }

    #[test]
    fn ordinary_writer_migrate_store_refuses_behind_database_without_migrating() {
        let mut conn = at_version_62();
        let path = Path::new(":memory:");
        let store = Store {
            file: path.to_path_buf(),
            ..Store::state(&Home::at_user_home(PathBuf::from("/")))
        };
        let refused = migrate_store(&mut conn, &store, Behind::Refuse);
        assert!(
            matches!(
                refused,
                Err(StoreError::Behind { found, known, .. })
                    if found == 62 && known == schema_version()
            ),
            "ordinary writer must refuse a behind store instead of migrating it: {refused:?}"
        );
        assert_eq!(user_version(&conn, path).unwrap(), 62);
    }

    fn at_version_62() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        conn.execute_batch(_schema::SCHEMA.create).unwrap();
        conn.pragma_update(None, "user_version", _schema::SCHEMA.baseline.get())
            .unwrap();
        conn
    }

    #[test]
    fn version_63_drops_dead_tables_unifies_surface_cursors_and_normalizes_retired_drivers() {
        let mut conn = at_version_62();
        assert_eq!(user_version(&conn, Path::new(":memory:")).unwrap(), 62);

        conn.execute_batch(
            "INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
             VALUES
               ('t-alpha', 'demo', 'alpha', 'change', 'active', '2026-12-01T00:00:00Z', '{\"person\":\"dev\"}', 1, 'skip', 1),
               ('t-beta',  'demo', 'beta',  'change', 'active', '2026-12-01T00:00:00Z', '{\"person\":\"dev\"}', 1, 'skip', 1);

             -- Seed dead tables & columns that v63 drops.
             INSERT INTO standing_bindings VALUES ('p', 'demo', 't3:s');
             INSERT INTO standing_starts VALUES ('p', 'demo', '2026-12-01T00:00:00Z', 0);
             INSERT INTO conversation_links VALUES ('l1', 'src', 'a', 'b', 1, NULL);
             INSERT INTO conversation_relay_positions VALUES ('l1', 'a', 'b', '{}', '[]', '[]', NULL, '{}', NULL);
             INSERT INTO provider_deferrals VALUES ('demo', '2026-12-10T00:00:00Z');

             -- Seed both old cursor tables and obsolete ETag validators (plus one kept validator).
             INSERT INTO github_mention_cursors VALUES
               ('t-alpha', 'surface:issue_comments', 11, 'issue-comment:5', '2026-12-05T10:00:00Z'),
               ('t-alpha', 'thread:issue:11', 11, 'issue-comment:5', '2026-12-05T10:00:00Z');
             INSERT INTO review_input_cursors VALUES
               ('demo', 42, 'surface:pr_reviews', 'pr-review:9', '2026-12-05T11:00:00Z');
             INSERT INTO request_validators VALUES
               ('demo', 'mentions:t-alpha:issue_comments:11', '\"e1\"', ''),
               ('demo', 'coreview:42:pr_reviews', '\"e2\"', ''),
               ('demo', 'review:pulls:page:1', '\"e3\"', '[]');

             -- Seed retired driver bindings with PK collision & prepare lane:
             -- 1. Unreleased prepare-orchestrator driver -> released in place, lane normalized to work.
             INSERT INTO session_bindings (todo_id, role, attempt, runtime, semantic_key, session, branch, evidence)
             VALUES (
               't-alpha', 'prepare-orchestrator', 1, 't3', 'instrukt:todo:demo/t-alpha:prepare-orchestrator:1',
               't3:prep-1', 'alpha/prepare',
               '{\"role\":\"prepare-orchestrator\",\"attempt\":1,\"assignment\":\"driver\",\"lane\":\"prepare\",\"semantic_key\":\"instrukt:todo:demo/t-alpha:prepare-orchestrator:1\",\"session\":\"t3:prep-1\",\"released_at\":null}'
             );
             -- 2. Bound work-orchestrator attempt 1 (collides with existing todo-owner attempt 1) -> todo-owner attempt 1, existing todo-owner bumped to attempt 2.
             INSERT INTO session_bindings (todo_id, role, attempt, runtime, semantic_key, session, branch, evidence)
             VALUES (
               't-alpha', 'work-orchestrator', 1, 't3', 'instrukt:todo:demo/t-alpha:work-orchestrator:1',
               't3:work-1', 'alpha/work',
               '{\"role\":\"work-orchestrator\",\"attempt\":1,\"assignment\":\"driver\",\"lane\":\"work\",\"semantic_key\":\"instrukt:todo:demo/t-alpha:work-orchestrator:1\",\"session\":\"t3:work-1\",\"released_at\":\"2026-12-02T00:00:00Z\"}'
             );
             INSERT INTO session_bindings (todo_id, role, attempt, runtime, semantic_key, session, branch, evidence)
             VALUES (
               't-alpha', 'todo-owner', 1, 't3', 'instrukt:todo:demo/t-alpha:todo-owner:1',
               't3:owner-1', 'alpha/work',
               '{\"role\":\"todo-owner\",\"attempt\":1,\"assignment\":\"driver\",\"lane\":\"work\",\"semantic_key\":\"instrukt:todo:demo/t-alpha:todo-owner:1\",\"session\":\"t3:owner-1\",\"released_at\":null}'
             );
             -- 3. Unbound unstarted todo-orchestrator (no runtime_bindings) -> released in place, keeps retired role so it does not shadow resumable drivers.
             INSERT INTO session_bindings (todo_id, role, attempt, runtime, semantic_key, session, branch, evidence)
             VALUES (
               't-beta', 'todo-orchestrator', 1, 't3', 'instrukt:todo:demo/t-beta:todo-orchestrator:1',
               NULL, 'beta/work',
               '{\"role\":\"todo-orchestrator\",\"attempt\":1,\"assignment\":\"driver\",\"lane\":\"work\",\"semantic_key\":\"instrukt:todo:demo/t-beta:todo-orchestrator:1\",\"session\":null,\"released_at\":null}'
             );
             -- 4. Unbound todo-orchestrator WITH runtime_bindings start evidence -> migrated to todo-owner so reconciliation stays required.
             INSERT INTO runtime_bindings (runtime, semantic_key, kind, project, subject, session, checkout, accepted)
             VALUES ('t3', 'instrukt:todo:demo/t-beta:todo-orchestrator:2', 'todo', 'demo', 't-beta', 't3:pending-2', '/tmp/ws', 0);
             INSERT INTO session_bindings (todo_id, role, attempt, runtime, semantic_key, session, branch, evidence)
             VALUES (
               't-beta', 'todo-orchestrator', 2, 't3', 'instrukt:todo:demo/t-beta:todo-orchestrator:2',
               NULL, 'beta/work',
               '{\"role\":\"todo-orchestrator\",\"attempt\":2,\"assignment\":\"driver\",\"lane\":\"work\",\"semantic_key\":\"instrukt:todo:demo/t-beta:todo-orchestrator:2\",\"session\":null,\"released_at\":null}'
             );

             -- Seed executions rows including retired collision and prepare-orchestrator.
             INSERT INTO executions VALUES
               ('demo', 't-alpha', 'prepare-orchestrator', 't3:prep-1', 'prep', 0, 0),
               ('demo', 't-alpha', 'work-orchestrator', 't3:work-1', 'work', 1, 0),
               ('demo', 't-alpha', 'todo-owner', 't3:owner-1', 'work', 0, 1),
               ('demo', 't-beta',  'todo-orchestrator', 't3:beta-1', 'work', 1, 0);",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        // Dead tables and legacy_evidence column are gone.
        for dropped in [
            "standing_bindings",
            "standing_starts",
            "conversation_links",
            "conversation_relay_positions",
            "provider_deferrals",
            "github_mention_cursors",
            "review_input_cursors",
        ] {
            let count: u64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [dropped],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{dropped} must be dropped at v63");
        }
        let has_legacy_evidence: u64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('runtime_generations') WHERE name='legacy_evidence'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_legacy_evidence, 0);

        // Unified github_surface_cursors carries both migrated mention and review scopes.
        let cursors: Vec<(String, u64, String, String)> = conn
            .prepare(
                "SELECT project, number, scope_key, last_comment_key
                 FROM github_surface_cursors
                 ORDER BY project, number, scope_key",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            cursors,
            vec![
                (
                    "demo".into(),
                    11,
                    "mention:t-alpha:surface:issue_comments".into(),
                    "issue-comment:5".into(),
                ),
                (
                    "demo".into(),
                    11,
                    "mention:t-alpha:thread:issue:11".into(),
                    "issue-comment:5".into(),
                ),
                (
                    "demo".into(),
                    42,
                    "review:surface:pr_reviews".into(),
                    "pr-review:9".into(),
                ),
            ]
        );

        // Obsolete mentions:/coreview: validators dropped; review: validator preserved.
        let validators: Vec<String> = conn
            .prepare("SELECT request FROM request_validators ORDER BY request")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(validators, vec!["review:pulls:page:1".to_owned()]);

        // Verify t-alpha session_bindings normalized in rowid order with semantic keys intact.
        let alpha_rows: Vec<(String, i64, String, Option<String>, String)> = conn
            .prepare(
                "SELECT role, attempt, semantic_key, released_at, evidence
                 FROM session_bindings
                 WHERE todo_id='t-alpha'
                 ORDER BY rowid ASC",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(alpha_rows.len(), 3);
        // 1. prepare-orchestrator released in place, lane rewritten to work.
        assert_eq!(alpha_rows[0].0, "prepare-orchestrator");
        assert!(alpha_rows[0].3.is_some());
        let ev0: serde_json::Value = serde_json::from_str(&alpha_rows[0].4).unwrap();
        assert_eq!(ev0["lane"], "work");
        assert!(ev0["released_at"].is_string());
        // 2. work-orchestrator -> todo-owner attempt 1, semantic_key preserved.
        assert_eq!(alpha_rows[1].0, "todo-owner");
        assert_eq!(alpha_rows[1].1, 1);
        assert_eq!(
            alpha_rows[1].2,
            "instrukt:todo:demo/t-alpha:work-orchestrator:1"
        );
        let ev1: serde_json::Value = serde_json::from_str(&alpha_rows[1].4).unwrap();
        assert_eq!(ev1["role"], "todo-owner");
        assert_eq!(ev1["attempt"], 1);
        // 3. existing todo-owner bumped to attempt 2 cleanly without PK conflict.
        assert_eq!(alpha_rows[2].0, "todo-owner");
        assert_eq!(alpha_rows[2].1, 2);
        assert_eq!(alpha_rows[2].2, "instrukt:todo:demo/t-alpha:todo-owner:1");
        let ev2: serde_json::Value = serde_json::from_str(&alpha_rows[2].4).unwrap();
        assert_eq!(ev2["role"], "todo-owner");
        assert_eq!(ev2["attempt"], 2);

        // Verify t-beta: unstarted unbound retired released in place; runtime-backed migrated to todo-owner.
        let beta_rows: Vec<(String, i64, Option<String>)> = conn
            .prepare(
                "SELECT role, attempt, released_at
                 FROM session_bindings
                 WHERE todo_id='t-beta'
                 ORDER BY rowid ASC",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(beta_rows[0].0, "todo-orchestrator");
        assert!(beta_rows[0].2.is_some());
        assert_eq!(beta_rows[1].0, "todo-owner");
        assert_eq!(beta_rows[1].1, 2);
        assert!(beta_rows[1].2.is_none());

        // Verify executions migrated cleanly with flags merged and prepare-orchestrator removed.
        let execs: Vec<(String, String, String, i64, i64)> = conn
            .prepare(
                "SELECT todo_id, role, session, recovery_sent, anomaly_raised
                 FROM executions
                 ORDER BY todo_id, role",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            execs,
            vec![
                (
                    "t-alpha".into(),
                    "todo-owner".into(),
                    "t3:owner-1".into(),
                    1,
                    1
                ),
                (
                    "t-beta".into(),
                    "todo-owner".into(),
                    "t3:beta-1".into(),
                    1,
                    0
                ),
            ]
        );
    }

    fn at_version_63() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        let target = 63usize - _schema::SCHEMA.baseline.get() as usize;
        conn.execute_batch(_schema::SCHEMA.create).unwrap();
        for (i, step) in _schema::SCHEMA.migrations[..target].iter().enumerate() {
            let version = _schema::SCHEMA.baseline.get() + i as u32 + 1;
            let tx = conn.transaction().unwrap();
            match step {
                Migration::Sql(sql) => tx.execute_batch(sql).unwrap(),
                Migration::Step(run) => run(&tx).unwrap(),
            }
            tx.pragma_update(None, "user_version", version).unwrap();
            tx.commit().unwrap();
        }
        conn
    }

    #[test]
    fn version_79_leaves_every_recorded_turn_with_the_agent_of_its_conversation() {
        let mut conn = at_version(78);
        conn.execute_batch(
            "INSERT INTO conversation_turns (company, connector, conversation, message, sender, is_direct, attempt_status, retry_count, boundary, updated_at)
             VALUES ('acme', 'slack', 'C1/1.0', '1.0', 'U1', 0, 'dispatched', 0, 'b', '2030-01-01T00:00:00Z');",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();

        let turn: (String, String, Option<String>) = conn
            .query_row(
                "SELECT conversation, attempt_status, channel FROM conversation_turns",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(turn, ("C1/1.0".into(), "dispatched".into(), None));
    }

    #[test]
    fn version_64_drops_poll_deferrals_and_key_locks_backfills_feedback_age_and_merges_agent_quota()
    {
        let mut conn = at_version_63();
        assert_eq!(user_version(&conn, Path::new(":memory:")).unwrap(), 63);
        let feedback_key = format!("instrukt:feedback:{}", "a".repeat(64));

        conn.execute_batch(&format!(
            "INSERT INTO poll_deferrals (project, until, cause)
             VALUES ('demo', '2030-01-01T00:05:00Z', 'rate limited');

             INSERT INTO request_validators (project, request, etag, body)
             VALUES ('demo', 'https://api.github.com/repos/a/b/commits/1/status', '\"e1\"', '{{\"state\":\"success\"}}');

             INSERT INTO runtime_bindings (runtime, semantic_key, kind, project, subject, session, checkout, accepted, generation)
             VALUES
               ('t3', '{feedback_key}', 'feedback', NULL, '{feedback_key}', 't3:fb-1', '/tmp/platform', 1, 1),
               ('t3', 'instrukt:standing:coord@demo', 'standing', 'demo', 'coord', 't3:st-1', '/tmp/demo', 1, 1);

             INSERT INTO runtime_key_locks (runtime, semantic_key, project, owner, acquired_at)
             VALUES
               ('t3', '{feedback_key}', NULL, NULL, '2030-01-06T03:15:10Z'),
               ('t3', 'instrukt:standing:coord@demo', 'demo', NULL, '2030-01-06T03:00:00Z');

             -- Overlapping manual + quota marks for the same (agent, model) must both survive.
             INSERT INTO agent_availability (agent, model, status, status_until, reason)
             VALUES
               ('codex', 'gpt-6', 'degraded', '2030-01-07T00:00:00Z', 'manual note'),
               ('claude', '', 'unavailable', NULL, 'paused');
             INSERT INTO agent_quota (agent, model, status, status_until, reason)
             VALUES
               ('codex', 'gpt-6', 'unavailable', '2030-01-06T05:00:00Z', 'usage window full');"
        ))
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        for dropped in ["poll_deferrals", "runtime_key_locks", "agent_quota"] {
            let count: u64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [dropped],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{dropped} must be dropped at v64");
        }

        // Request validators preserved untouched.
        let retained_body: String = conn
            .query_row(
                "SELECT body FROM request_validators WHERE project='demo'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retained_body, "{\"state\":\"success\"}");

        // Feedback binding backfilled from runtime_key_locks.acquired_at; non-feedback left NULL.
        let fb_attempt: Option<String> = conn
            .query_row(
                "SELECT last_start_attempt_at FROM runtime_bindings WHERE semantic_key=?1",
                [&feedback_key],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fb_attempt.as_deref(), Some("2030-01-06T03:15:10Z"));
        let standing_attempt: Option<String> = conn
            .query_row(
                "SELECT last_start_attempt_at FROM runtime_bindings WHERE semantic_key='instrukt:standing:coord@demo'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(standing_attempt, None);

        // Both manual and quota rows coexist cleanly in agent_availability.
        let marks: Vec<(String, String, String, String, Option<String>)> = conn
            .prepare(
                "SELECT agent, model, source, status, reason
                 FROM agent_availability
                 ORDER BY agent, model, source",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            marks,
            vec![
                (
                    "claude".into(),
                    "".into(),
                    "manual".into(),
                    "unavailable".into(),
                    Some("paused".into()),
                ),
                (
                    "codex".into(),
                    "gpt-6".into(),
                    "manual".into(),
                    "degraded".into(),
                    Some("manual note".into()),
                ),
                (
                    "codex".into(),
                    "gpt-6".into(),
                    "quota".into(),
                    "unavailable".into(),
                    Some("usage window full".into()),
                ),
            ]
        );
    }

    fn at_version_64() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        let target = 64usize - _schema::SCHEMA.baseline.get() as usize;
        conn.execute_batch(_schema::SCHEMA.create).unwrap();
        for (i, step) in _schema::SCHEMA.migrations[..target].iter().enumerate() {
            let version = _schema::SCHEMA.baseline.get() + i as u32 + 1;
            let tx = conn.transaction().unwrap();
            match step {
                Migration::Sql(sql) => tx.execute_batch(sql).unwrap(),
                Migration::Step(run) => run(&tx).unwrap(),
            }
            tx.pragma_update(None, "user_version", version).unwrap();
            tx.commit().unwrap();
        }
        conn
    }

    #[test]
    fn version_65_forward_migrates_legacy_withdrawal_intents_preserving_recovery_evidence() {
        let mut conn = at_version_64();
        assert_eq!(user_version(&conn, Path::new(":memory:")).unwrap(), 64);

        let sha = "a".repeat(40);
        let worktrees_deleted = r#"[{"path":"/tmp/wt-released","released":true},{"path":"/tmp/wt-kept","released":false}]"#;
        conn.execute_batch(&format!(
            "INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, claim_machine, claim_session, claim_at, sequence)
             VALUES
               ('t-deleted', 'demo', 'deleted-todo', 'change', 'active', '2026-12-01T00:00:00Z', '{{\"person\":\"dev\"}}', 3, 'skip', 'm1', 't3:s1', '2026-12-01T00:00:00Z', 1),
               ('t-pending', 'demo', 'pending-todo', 'change', 'iceboxed', '2026-12-01T00:00:00Z', '{{\"person\":\"dev\"}}', 2, 'skip', NULL, NULL, NULL, 2);
             INSERT INTO reflections (todo_id, issue_number, issue_id, remote_revision, pending, etag, reviews, pull_closed, refusals, sign_off_reflected)
             VALUES
               ('t-deleted', 11, 1011, 3, 0, '\"etag-del\"', '[]', 0, '[]', 0),
               ('t-pending', 12, 1012, 2, 0, '\"etag-pend\"', '[]', 0, '[]', 0);
             INSERT INTO request_validators (project, request, etag, body)
             VALUES
               ('demo', 'surface:mention:t-deleted:issue:11', '\"e1\"', ''),
               ('demo', 'surface:mention:t-pending:issue:12', '\"e2\"', ''),
               ('demo', 'surface:mention:t-other:issue:99', '\"e3\"', '');
             INSERT INTO github_surface_cursors (project, number, scope_key, last_comment_key, last_comment_at)
             VALUES
               ('demo', 11, 'mention:t-deleted:surface:issue', 'c1', '2026-12-01T00:00:00Z'),
               ('demo', 12, 'mention:t-pending:surface:issue', 'c2', '2026-12-01T00:00:00Z');
             INSERT INTO withdrawal_intents (todo_id, branch, branch_head, worktrees, workspace_path, workspace, branch_state, started_at)
             VALUES
               ('t-deleted', 'deleted-todo/work', '{sha}', '{worktrees_deleted}', '/tmp/ws1', 'released', 'deleted', '2026-12-01T00:05:00Z'),
               ('t-pending', 'pending-todo/work', '{sha}', '[]', '/tmp/ws2', 'present', 'pending', '2026-12-01T00:06:00Z');"
        ))
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        // withdrawal_intents table is dropped cleanly.
        let dropped: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='withdrawal_intents'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dropped, 0);

        // branch_state = 'deleted' finalizes as removed preserving ReleasedBranch & released worktrees.
        let (del_status, del_at, del_from, del_removal, del_claim, del_rev): (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
        ) = conn
            .query_row(
                "SELECT status, removed_at, removed_from, removal, claim_session, revision FROM todos WHERE id = 't-deleted'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(del_status, "removed");
        assert_eq!(del_at.as_deref(), Some("2026-12-01T00:05:00Z"));
        assert_eq!(del_from.as_deref(), Some("active"));
        assert_eq!(del_claim, None);
        assert_eq!(del_rev, 4);
        let parsed: serde_json::Value =
            serde_json::from_str(del_removal.as_deref().unwrap()).unwrap();
        assert_eq!(parsed["branch"]["name"], "deleted-todo/work");
        assert_eq!(parsed["branch"]["head"], sha);
        assert_eq!(parsed["worktrees"], serde_json::json!(["/tmp/wt-released"]));

        // branch_state = 'pending' stays live so `instrukt todo remove` can re-run cleanly.
        let (pend_status, pend_at, pend_removal, pend_rev): (
            String,
            Option<String>,
            Option<String>,
            i64,
        ) = conn
            .query_row(
                "SELECT status, removed_at, removal, revision FROM todos WHERE id = 't-pending'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(pend_status, "iceboxed");
        assert_eq!(pend_at, None);
        assert_eq!(pend_removal, None);
        assert_eq!(pend_rev, 2);

        // Reflections and mention validators/cursors updated accurately.
        let (del_pending, del_etag): (i64, Option<String>) = conn
            .query_row(
                "SELECT pending, etag FROM reflections WHERE todo_id = 't-deleted'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((del_pending, del_etag), (1, None));
        let (pend_pending, pend_etag): (i64, Option<String>) = conn
            .query_row(
                "SELECT pending, etag FROM reflections WHERE todo_id = 't-pending'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((pend_pending, pend_etag), (0, None));

        let remaining_validators: Vec<String> = conn
            .prepare("SELECT request FROM request_validators ORDER BY request")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            remaining_validators,
            vec!["surface:mention:t-other:issue:99"]
        );

        let remaining_cursors: Vec<String> = conn
            .prepare("SELECT scope_key FROM github_surface_cursors ORDER BY scope_key")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(remaining_cursors, vec!["mention:t-pending:surface:issue"]);
    }

    #[test]
    fn version_65_migrates_rollover_bindings_unsent_sign_ins_and_drops_retired_schema() {
        let mut conn = at_version_64();
        assert_eq!(user_version(&conn, Path::new(":memory:")).unwrap(), 64);

        conn.execute_batch(
            "INSERT INTO connector_states (company, connector, state, failure, updated_at)
             VALUES ('acme', 'slack', 'connected', NULL, '2026-12-01T00:00:00Z');

             INSERT INTO connected_conversations
                 (company, connector, conversation, semantic_key, opening, request, session, failure,
                  display_title, role, session_scope, opening_conversation, needs_explicit_rollover)
             VALUES
                 ('acme', 'slack', 'C-rollover', 'instrukt:conversation:acme:slack:C-rollover',
                  'open-1', '{\"req\":1}', 't3:old-sess', NULL, 'Rollover', 'company-agent',
                  'conversation', 'C-rollover', 1),
                 ('acme', 'slack', 'C-keep', 'instrukt:conversation:acme:slack:C-keep',
                  'open-2', '{\"req\":2}', 't3:keep-sess', NULL, 'Keep', 'company-agent',
                  'conversation', 'C-keep', 0);

             INSERT INTO runtime_bindings
                 (runtime, semantic_key, kind, project, subject, session, checkout, accepted, generation)
             VALUES
                 ('t3', 'instrukt:conversation:acme:slack:C-rollover', 'standing', 'acme',
                  'instrukt:conversation:acme:slack:C-rollover', 't3:old-sess', '/tmp/acme', 1, 2),
                 ('t3', 'instrukt:conversation:acme:slack:C-keep', 'standing', 'acme',
                  'instrukt:conversation:acme:slack:C-keep', 't3:keep-sess', '/tmp/acme', 1, 1);

             INSERT INTO runtime_inputs
                 (runtime, session, input_id, intent, content, state, kind, arrived_at, waiting)
             VALUES
                 ('t3', 'old-sess', 'in-pending', 'followup', 'hello', 'pending', 'turn', '2026-12-01T00:00:00Z', 0),
                 ('t3', 'old-sess', 'in-accepted', 'followup', 'hi', 'accepted', 'turn', '2026-12-01T00:00:01Z', 1),
                 ('t3', 'old-sess', 'in-entered', 'followup', 'done', 'entered', 'turn', '2026-12-01T00:00:02Z', 0),
                 ('t3', 'keep-sess', 'in-keep', 'followup', 'stay', 'pending', 'turn', '2026-12-01T00:00:03Z', 0);

             INSERT INTO mcp_sign_ins
                 (state_digest, company, person, server, return_id, resource, scopes, generation,
                  connector, conversation, message, recipient, code_verifier, nonce, link,
                  created_at, expires_at, state, link_sent_at, told_at, closed_at, failure)
             VALUES
                 ('unsent-company', 'acme', 'a@example.com', 'erp', 'ret-1', 'https://erp.example', 'openid', 0,
                  'slack', 'D1', 'm1', 'U1', 'v-unsent', 'n-unsent', 'https://id.example/auth?state=1',
                  '2026-12-01T00:00:00Z', '2026-12-01T00:10:00Z', 'open', NULL, NULL, NULL, NULL),
                 ('sent-company', 'acme', 'b@example.com', 'erp', 'ret-1', 'https://erp.example', 'openid', 0,
                  'slack', 'D2', 'm2', 'U2', 'v-sent', 'n-sent', NULL,
                  '2026-12-01T00:00:00Z', '2026-12-01T00:10:00Z', 'open', '2026-12-01T00:00:05Z', NULL, NULL, NULL),
                 ('open-operator', '', '', 'erp', 'ret-2', 'https://erp.example', 'openid', 0,
                  '', '', '', '', 'v-op', 'n-op', 'https://id.example/auth?state=op',
                  '2026-12-01T00:00:00Z', '2026-12-01T00:10:00Z', 'open', NULL, NULL, NULL, NULL);",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        // Retired tables dropped.
        for dropped in ["withdrawal_intents", "connector_states"] {
            let count: u64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [dropped],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{dropped} must be dropped at v65");
        }

        // Retired columns dropped.
        let cc_cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('connected_conversations')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(!cc_cols.iter().any(|c| c == "needs_explicit_rollover"));

        let si_cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('mcp_sign_ins')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for dropped in ["link", "link_sent_at", "told_at"] {
            assert!(
                !si_cols.iter().any(|c| c == dropped),
                "mcp_sign_ins.{dropped} must be dropped"
            );
        }

        // Rollover conversation archived into runtime_generations, removed from runtime_bindings,
        // pending/accepted inputs failed, and conversation binding columns cleared.
        let archived_gen: Option<(i64, Option<String>)> = conn
            .query_row(
                "SELECT generation, session FROM runtime_generations WHERE semantic_key = 'instrukt:conversation:acme:slack:C-rollover'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap();
        assert_eq!(archived_gen, Some((2, Some("t3:old-sess".into()))));

        let remaining_bindings: Vec<String> = conn
            .prepare("SELECT semantic_key FROM runtime_bindings ORDER BY semantic_key")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            remaining_bindings,
            vec!["instrukt:conversation:acme:slack:C-keep"]
        );

        let inputs: Vec<(String, String, i64)> = conn
            .prepare("SELECT input_id, state, waiting FROM runtime_inputs ORDER BY input_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            inputs,
            vec![
                ("in-accepted".into(), "failed".into(), 0),
                ("in-entered".into(), "entered".into(), 0),
                ("in-keep".into(), "pending".into(), 0),
                ("in-pending".into(), "failed".into(), 0),
            ]
        );

        let rollover_cc: (Option<String>, Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT session, request, opening, opening_conversation FROM connected_conversations WHERE conversation = 'C-rollover'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(rollover_cc, (None, None, None, None));

        let keep_cc: (Option<String>, Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT session, request, opening, opening_conversation FROM connected_conversations WHERE conversation = 'C-keep'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            keep_cc,
            (
                Some("t3:keep-sess".into()),
                Some("{\"req\":2}".into()),
                Some("open-2".into()),
                Some("C-keep".into()),
            )
        );

        // Unsent open company sign-in closed as undelivered with secrets cleared;
        // already-sent company sign-in and open operator sign-in remain open intact.
        let (u_state, u_ver, u_nonce, u_closed, u_fail): (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = conn
            .query_row(
                "SELECT state, code_verifier, nonce, closed_at, failure FROM mcp_sign_ins WHERE state_digest = 'unsent-company'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(u_state, "undelivered");
        assert_eq!(u_ver, None);
        assert_eq!(u_nonce, None);
        assert!(u_closed.is_some());
        assert!(u_fail.is_some());

        for (digest, expected_verifier) in [("sent-company", "v-sent"), ("open-operator", "v-op")] {
            let (state, verifier): (String, Option<String>) = conn
                .query_row(
                    "SELECT state, code_verifier FROM mcp_sign_ins WHERE state_digest = ?1",
                    [digest],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(state, "open", "{digest} must remain open");
            assert_eq!(verifier.as_deref(), Some(expected_verifier));
        }

        // Idempotent re-open at the current schema.
        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );
    }
    #[test]
    fn version_69_adds_nullable_scopes_column_to_mcp_registrations() {
        let mut conn = at_version(68);

        conn.execute_batch(
            "INSERT INTO mcp_registrations (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at, signed_return)
             VALUES
               ('ret-dyn-v68', 'acme', 'erpnext', NULL, 'https://erp.example', 0, 'cid-1', NULL, NULL, 'https://in.example/hooks/inbound/sign-in/ret-dyn-v68', '2030-01-01T00:00:00Z', NULL, NULL),
               ('ret-decl-v68', NULL, NULL, 'google', 'https://accounts.google.com', 1, 'cid-2', NULL, 'digest', 'https://in.example/hooks/inbound/sign-in/ret-decl-v68', '2030-01-01T00:00:00Z', NULL, NULL);",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        let migrated: Vec<(String, Option<String>)> = conn
            .prepare("SELECT return_id, scopes FROM mcp_registrations ORDER BY return_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            migrated,
            vec![("ret-decl-v68".into(), None), ("ret-dyn-v68".into(), None),]
        );

        conn.execute(
            "INSERT INTO mcp_registrations (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at, signed_return, scopes)
             VALUES ('ret-dyn-v69', 'acme', 'books', NULL, 'https://books.example', 0, 'cid-3', NULL, NULL, 'https://in.example/hooks/inbound/sign-in/ret-dyn-v69', '2030-01-02T00:00:00Z', NULL, NULL, 'all openid')",
            [],
        )
        .unwrap();
        let stored_scopes: Option<String> = conn
            .query_row(
                "SELECT scopes FROM mcp_registrations WHERE return_id = 'ret-dyn-v69'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored_scopes.as_deref(), Some("all openid"));
    }

    #[test]
    fn migration_v70_adds_nullable_voice_echo_attempted_at_to_conversation_turns() {
        let mut conn = at_version(69);

        conn.execute(
            "INSERT INTO conversation_turns(company,connector,conversation,message,sender,is_direct,attempt_status,retry_count,updated_at)
             VALUES ('acme','slack','D1','1.0','U1',1,'dispatched',0,'2026-12-21T00:00:00Z')",
            [],
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        let existing_echo: Option<String> = conn
            .query_row(
                "SELECT voice_echo_attempted_at FROM conversation_turns WHERE company='acme' AND connector='slack' AND conversation='D1' AND message='1.0'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(existing_echo, None);

        conn.execute(
            "UPDATE conversation_turns SET voice_echo_attempted_at='2026-12-21T00:01:00Z' WHERE company='acme' AND connector='slack' AND conversation='D1' AND message='1.0'",
            [],
        )
        .unwrap();
        let recorded: Option<String> = conn
            .query_row(
                "SELECT voice_echo_attempted_at FROM conversation_turns WHERE company='acme' AND connector='slack' AND conversation='D1' AND message='1.0'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded.as_deref(), Some("2026-12-21T00:01:00Z"));
    }

    #[test]
    fn version_71_adds_unrecorded_role_choices_to_the_wake_up_row() {
        let mut conn = at_version(70);
        conn.execute(
            "INSERT INTO wakeups(last_at,last_sweep_at) VALUES ('2030-01-01T10:01:00Z','2030-01-01T10:00:00Z')",
            [],
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();

        let row = |conn: &Connection| -> (String, String, Option<String>) {
            conn.query_row(
                "SELECT last_at,last_sweep_at,role_choices FROM wakeups",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };
        let kept = (
            "2030-01-01T10:01:00Z".to_owned(),
            "2030-01-01T10:00:00Z".to_owned(),
        );
        assert_eq!(row(&conn), (kept.0.clone(), kept.1.clone(), None));
        conn.execute("UPDATE wakeups SET role_choices='{}'", [])
            .unwrap();
        assert_eq!(row(&conn), (kept.0, kept.1, Some("{}".into())));
    }

    #[test]
    fn version_72_records_no_account_for_the_logins_already_kept() {
        let mut conn = at_version(71);
        conn.execute(
            "INSERT INTO mcp_logins(company,person,server,resource,return_id,access_token,signed_in_at)
             VALUES ('acme','ada@example.com','archive','https://mcp.example.com','r1','enc:v1:a','2030-01-01T10:00:00Z')",
            [],
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();

        let kept: (String, Option<String>) = conn
            .query_row("SELECT person,account FROM mcp_logins", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(kept, ("ada@example.com".into(), None));
    }

    #[test]
    fn version_73_brings_kept_conversation_titles_to_their_current_form() {
        let mut conn = at_version(72);
        conn.execute_batch(
            "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,display_title)
             VALUES ('acme','slack','C1:1','k1','acme · #ops · \"DM with acme · Q4\"'),
                    ('acme','slack','C2:1','k2',NULL),
                    ('acme','slack','D1','k3','acme · DM with Ada'),
                    ('acme-labs','slack','','k4','acme-labs · slack');",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();

        let titles: Vec<Option<String>> = conn
            .prepare("SELECT display_title FROM connected_conversations ORDER BY semantic_key")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            titles,
            [
                Some("#ops · \"DM with acme · Q4\"".into()),
                None,
                Some("DM Ada".into()),
                Some("slack".into()),
            ]
        );
    }

    #[test]
    fn version_74_records_no_edit_for_the_turns_already_kept() {
        let mut conn = at_version(73);
        conn.execute(
            "INSERT INTO conversation_turns(company,connector,conversation,message,sender,is_direct,attempt_status,retry_count,updated_at)
             VALUES ('acme','slack','D1','1.0','U1',1,'dispatched',0,'2030-01-01T10:00:00Z')",
            [],
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();

        let kept: (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT message,edited_at,edit_feedback_at FROM conversation_turns",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(kept, ("1.0".into(), None, None));
    }

    #[test]
    fn version_75_places_no_earlier_todo_elsewhere_and_drops_a_placement_with_its_todo() {
        let mut conn = at_version(74);
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        conn.execute(
            "INSERT INTO todos(id,project,slug,kind,status,created_at,created_by,revision,catch_up,sequence)
             VALUES ('t1','demo','kept','change','active','2030-01-01T10:00:00Z','{}',1,'skip',1)",
            [],
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();

        let placements = |conn: &Connection| -> i64 {
            conn.query_row("SELECT count(*) FROM todo_placements", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(placements(&conn), 0);
        conn.execute(
            "INSERT INTO todo_placements(todo_id,computer,at,generation)
             VALUES ('t1','aa','2026-12-29T00:00:00Z',1)",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM todos WHERE id='t1'", []).unwrap();
        assert_eq!(placements(&conn), 0);
    }

    #[test]
    fn version_81_adds_nullable_adhoc_turns_at_to_wakeups() {
        let mut conn = at_version(80);
        conn.execute(
            "INSERT INTO wakeups(last_at, last_sweep_at) VALUES ('2030-01-01T10:00:00Z', '2030-01-01T09:55:00Z')",
            [],
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();

        let kept: (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT last_at, last_sweep_at, adhoc_turns_at FROM wakeups",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            kept,
            (
                "2030-01-01T10:00:00Z".into(),
                Some("2030-01-01T09:55:00Z".into()),
                None
            )
        );
    }
}
