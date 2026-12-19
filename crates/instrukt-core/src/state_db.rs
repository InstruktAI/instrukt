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
mod _snapshot;
mod _upgrade;

use std::collections::{BTreeMap, HashMap};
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
pub use _upgrade::StateUpgrade;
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
                "the state database at {} is at schema version {found}, older than the {baseline} this instrukt can bring forward",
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
                "{store} at {} is at schema version {found}, older than the {baseline} this instrukt can bring forward",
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

/// Callback computing compact `packet_ref` from `(content, boundary)` during
/// schema v51 backfill without inverting crate dependencies.
pub type PacketRefFn<'a> = dyn Fn(&str, &str) -> Option<String> + Sync + 'a;

/// Context supplied at the upgrade boundary to schema migrations that reconcile
/// pre-read state or call bounded-context helpers without inverting crate
/// dependencies.
#[derive(Default)]
pub struct StateMigrationContext<'a> {
    /// Pre-read `MAX(retained_until)` per `(company, connector)` from legacy
    /// `state/connector-read-back.sqlite` before migration v51 runs.
    pub legacy_read_back_watermarks: BTreeMap<(String, String), i64>,
    /// Optional function computing compact `packet_ref` from `(content, boundary)`
    /// when backfilling pre-v51 `conversation_messages` into `conversation_turns`.
    pub packet_ref: Option<&'a PacketRefFn<'a>>,
    /// Machine-local `INSTRUKT_STATE_KEY` supplied at the upgrade boundary for
    /// schema v56 credential encryption when stored credentials exist.
    pub state_key: Option<&'a StateCredentialKey>,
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

    /// The schema version the store's file holds, read without migrating it,
    /// taking its lock or copying it; `None` when no file exists yet. A
    /// process that has not opened the file through SQLite reads the version
    /// from the file's header and its write-ahead log, within the subset of
    /// SQLite's file format `project/instrukt/spec/feature/work/state-database`
    /// declares, creating no side file; one that has reads it from a live
    /// connection that permits queries only.
    pub fn stored_schema(&self) -> Result<Option<u32>, StoreError> {
        let path = &self.file;
        refuse_database_links(self.name, path)?;
        if !path.exists() {
            return Ok(None);
        }
        if let Some(found) = _snapshot::user_version(self.name, path)? {
            return Ok(Some(found));
        }
        let conn = open_live(self.name, path)?;
        conn.pragma_update(None, "query_only", true)
            .map_err(StoreError::sqlite(self.name, path))?;
        stored_version(&conn, self.name, path).map(Some)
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

    /// Opens the store for reading without its lock; `None` when no file
    /// (or no schema) exists yet, which is empty state. The connection
    /// permits queries only and nothing is migrated, on disk or in memory: a
    /// store older than this build is refused with the `instrukt install`
    /// door, as are a newer one and one below its baseline. A
    /// [`StoreAccess::Snapshot`] read takes an in-memory image without
    /// opening the file on disk or creating side files, unless this process
    /// has opened it through SQLite, which then reads it live; a
    /// [`StoreAccess::Live`] read opens it through SQLite. Either refuses a
    /// store before SQLite opens it, when this process has not opened it,
    /// except that a Live read of a store holding an interrupted write's
    /// rollback journal opens it through SQLite first, which rolls the
    /// journal back, and refuses it after that; a Snapshot read refuses such
    /// a store with [`StoreError::RollbackPending`].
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
        let copied = match access {
            StoreAccess::Snapshot => _snapshot::read(self.name, path)?,
            StoreAccess::Live => match _snapshot::user_version(self.name, path) {
                Ok(Some(0)) => return Ok(None),
                Ok(Some(found)) => {
                    self.admit(path, found, behind)?;
                    None
                }
                // SQLite's own open below rolls an interrupted write's
                // journal back; its version is admitted after that.
                Ok(None) | Err(StoreError::RollbackPending { .. }) => None,
                Err(error) => return Err(error),
            },
        };
        let conn = match copied {
            Some(conn) => {
                configure(&conn, self.name, path)?;
                conn
            }
            None => open_live(self.name, path)?,
        };
        conn.pragma_update(None, "query_only", true)
            .map_err(StoreError::sqlite(self.name, path))?;
        let found = stored_version(&conn, self.name, path)?;
        if found == 0 {
            return Ok(None);
        }
        self.admit(path, found, behind)?;
        Ok(Some(conn))
    }
}

/// A live connection to the store at `path`, without its lock. It is
/// opened for writing, as every holder of the file opens it, so that the
/// open never reads the file outside SQLite to admit it at the fence. Every
/// caller permits queries only, and leaves the store's files as it found
/// them: a write-ahead log it found is left for a writer to checkpoint, and
/// one SQLite creates for it is removed again when it closes.
fn open_live(store: &'static str, path: &Path) -> Result<Connection, StoreError> {
    let found_log = _snapshot::sidecar(path, "-wal").exists();
    let conn = crate::fsx::open_database(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(StoreError::sqlite(store, path))?;
    if found_log {
        conn.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .map_err(StoreError::sqlite(store, path))?;
    }
    configure(&conn, store, path)?;
    Ok(conn)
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
        Self::open_with(
            store,
            Behind::Refuse,
            &StateMigrationContext::default(),
            sync,
            busy_timeout,
        )
    }

    /// Takes the store's lock, opens its file and applies every pending
    /// migration: the upgrade boundary's open.
    pub fn open_migrating(store: &Store) -> Result<Self, StoreError> {
        Self::open_migrating_with(store, &StateMigrationContext::default())
    }

    /// Takes the store's lock, opens its file and applies every pending
    /// migration with caller-supplied upgrade context.
    pub fn open_migrating_with(
        store: &Store,
        ctx: &StateMigrationContext<'_>,
    ) -> Result<Self, StoreError> {
        Self::open_with(store, Behind::Admit, ctx, SyncMode::Full, BUSY_TIMEOUT)
    }

    fn open_with(
        store: &Store,
        behind: Behind,
        ctx: &StateMigrationContext<'_>,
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
        migrate_store(&mut conn, store, behind, ctx)?;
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

    /// Rewrites the store without free pages (`VACUUM`) and truncates its
    /// write-ahead log (`PRAGMA wal_checkpoint(TRUNCATE)`), failing closed if
    /// any concurrent reader prevents complete WAL truncation within the
    /// connection's busy timeout.
    pub fn reclaim_truncate(&mut self) -> Result<(), StoreError> {
        let sql = StoreError::sqlite(self.store, &self.path);
        self.conn.execute_batch("VACUUM").map_err(&sql)?;
        let (busy, log, checkpointed): (i64, i64, i64) = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(&sql)?;
        if busy != 0 || log != 0 || checkpointed != 0 {
            let wal = _snapshot::sidecar(&self.path, "-wal");
            return Err(StoreError::invalid(
                self.store,
                &self.path,
                format!(
                    "could not truncate {} (busy={busy}, log={log}, checkpointed={checkpointed}); close open database readers and run `sqlite3 {} \"PRAGMA wal_checkpoint(TRUNCATE);\"`",
                    wal.display(),
                    self.path.display(),
                ),
            ));
        }
        Ok(())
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

fn configure(conn: &Connection, store: &'static str, path: &Path) -> Result<(), StoreError> {
    configure_with(conn, store, path, SyncMode::Full, BUSY_TIMEOUT)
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
fn migrate_store(
    conn: &mut Connection,
    store: &Store,
    behind: Behind,
    ctx: &StateMigrationContext<'_>,
) -> Result<(), StoreError> {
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
                Migration::StepWithContext(step) => step(&tx, ctx),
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
    migrate_with(conn, path, &StateMigrationContext::default())
}

#[cfg(test)]
fn migrate_with(
    conn: &mut Connection,
    path: &Path,
    ctx: &StateMigrationContext<'_>,
) -> Result<(), StateDbError> {
    let store = Store {
        file: path.to_path_buf(),
        ..Store::state(&Home::at_user_home(PathBuf::from("/")))
    };
    Ok(migrate_store(conn, &store, Behind::Admit, ctx)?)
}

/// Inspect an existing SQLite store; the connection permits queries only.
/// A process that has not opened the file through SQLite reads an in-memory
/// image, without opening a disk connection or creating sidecars; one that
/// has reads the file live.
pub fn inspect_file(path: &Path) -> Result<Option<Connection>, StateDbError> {
    refuse_database_links(STATE_DATABASE, path)?;
    if !path.exists() {
        return Ok(None);
    }
    let conn = match _snapshot::read(STATE_DATABASE, path)? {
        Some(conn) => conn,
        None => open_live(STATE_DATABASE, path)?,
    };
    conn.pragma_update(None, "query_only", true)
        .map_err(StateDbError::sqlite(path))?;
    Ok(Some(conn))
}

fn refuse_database_links(store: &'static str, path: &Path) -> Result<(), StoreError> {
    refuse_link(store, path)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        refuse_link(store, &_snapshot::sidecar(path, suffix))?;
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
    fn at_version_46(rows: &str) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(_schema::SCHEMA.create).unwrap();
        conn.execute_batch("DROP TABLE company_issuers;").unwrap();
        conn.execute_batch(rows).unwrap();
        conn.pragma_update(None, "user_version", 46).unwrap();
        conn
    }

    #[test]
    fn version_47_refuses_while_event_retries_are_in_progress() {
        let mut conn = at_version_46(
            "INSERT INTO event_attempts VALUES ('procedure-activation', 's', 'instrukt:events', '1-0', 2, 'a', 'b', 'failed');",
        );
        let refused = migrate(&mut conn, Path::new(":memory:")).unwrap_err();
        insta::assert_snapshot!(refused, @"the state database at :memory: failed: 1 event retries and 0 parkings are still in progress; let the earlier build drain them before this one");
        assert_eq!(user_version(&conn, Path::new(":memory:")).unwrap(), 46);
    }

    #[test]
    fn version_47_refuses_while_parkings_are_in_progress() {
        let mut conn = at_version_46(
            "INSERT INTO event_parking VALUES ('procedure-activation', 's', 'instrukt:events', '1-0', NULL, '{}');",
        );
        let refused = migrate(&mut conn, Path::new(":memory:")).unwrap_err();
        insta::assert_snapshot!(refused, @"the state database at :memory: failed: 0 event retries and 1 parkings are still in progress; let the earlier build drain them before this one");
        assert_eq!(user_version(&conn, Path::new(":memory:")).unwrap(), 46);
    }

    #[test]
    fn version_47_drops_the_delivery_bookkeeping() {
        let mut conn = at_version_46("");
        migrate(&mut conn, Path::new(":memory:")).unwrap();
        let left: u64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name IN ('event_attempts','event_parking','handled_events','consumer_cursors','consumer_outcomes','consumer_sources')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn version_49_migrates_stamps_drops_inbound_commands_and_adds_dispatch_command_id() {
        let mut conn = at_version_46("");
        conn.execute_batch(
            "DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
             DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;
             CREATE TABLE worktree_submissions (
                 project TEXT NOT NULL, worktree TEXT NOT NULL, submission_id TEXT NOT NULL,
                 branch TEXT NOT NULL, head TEXT NOT NULL, session TEXT, submitted_at TEXT NOT NULL,
                 PRIMARY KEY (project, worktree)
             );
             INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
             VALUES ('t1', 'demo', 'item', 'feature', 'active', '2026-11-01T00:00:00Z', '{\"person\":\"dev\"}', 1, 'skip', 3);
             INSERT INTO stamps (todo_id, sequence, fact, at, actor, model_provenance, evidence, source_comment)
             VALUES
               ('t1', 1, 'approval', '2026-11-01T00:01:00Z', '{\"github\":\"alice\"}', 'outside_session',
                '{\"gate\":\"prd\",\"by\":\"human\",\"target\":\"sha256:aaa\",\"carried_from\":null}', 4242),
               ('t1', 2, 'changes_requested', '2026-11-01T00:02:00Z', '{\"github\":\"alice\"}', 'outside_session',
                '{\"gate\":\"prd\",\"target\":\"sha256:aaa\",\"reason\":\"Clarify scope\"}', 4243),
               ('t1', 3, 'approval', '2026-11-01T00:03:00Z', '{\"session\":\"t3:s1\"}', 'outside_session',
                '{\"gate\":\"task\",\"by\":\"human\",\"target\":\"sha256:bbb\",\"carried_from\":null}', NULL);
             INSERT INTO reflections (todo_id, issue_number, issue_id, pending, pull_closed, comments_since)
             VALUES ('t1', 7, 700, 0, 0, '2026-11-01T00:02:00Z');
             INSERT INTO inbound_commands (todo_id, comment_id, reply, reply_pending, commanded_at)
             VALUES ('t1', 4242, 'Recorded', 0, '2026-11-01T00:01:00Z');
             PRAGMA user_version = 48;",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        // `source_comment_key` backfilled for GitHub rows and NULL for local rows.
        let keys: Vec<(u64, Option<String>, String)> = {
            let mut stmt = conn
                .prepare("SELECT sequence, source_comment_key, evidence FROM stamps WHERE todo_id = 't1' ORDER BY sequence")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(keys[0].1.as_deref(), Some("issue-comment:4242"));
        assert_eq!(keys[1].1.as_deref(), Some("issue-comment:4243"));
        assert_eq!(keys[2].1, None);
        for (_, _, evidence) in &keys {
            let obj: serde_json::Value = serde_json::from_str(evidence).unwrap();
            assert!(
                obj.get("decision_words")
                    .is_some_and(serde_json::Value::is_null)
            );
            assert!(
                obj.get("source_comment_url")
                    .is_some_and(serde_json::Value::is_null)
            );
            assert!(obj.get("writers").is_some_and(serde_json::Value::is_null));
        }
        let cr: serde_json::Value = serde_json::from_str(&keys[1].2).unwrap();
        assert_eq!(cr["reason"], "Clarify scope");

        // `inbound_commands` table, `stamps.source_comment`, and `reflections.comments_since` are gone.
        let inbound_exists: u64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'inbound_commands'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(inbound_exists, 0);
        let has_col = |table: &str, col: &str| -> bool {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            let names: Vec<String> = stmt
                .query_map([], |r| r.get(1))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            names.iter().any(|n| n == col)
        };
        assert!(!has_col("stamps", "source_comment"));
        assert!(has_col("stamps", "source_comment_key"));
        assert!(!has_col("reflections", "comments_since"));
        assert!(has_col("runtime_inputs", "dispatch_command_id"));
        let idx_exists: u64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='index' AND name IN (
                    'stamps_decision_source_key',
                    'runtime_inputs_dispatch_command',
                    'runtime_inputs_github_mention_id'
                 )",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx_exists, 3);

        // Unified `github_surface_cursors` replaces retired `github_mention_cursors`,
        // and the three rejected tables do not exist.
        let cursor_table: u64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name = 'github_surface_cursors'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cursor_table, 1);
        let rejected_tables: u64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN (
                    'github_mention_cursors',
                    'github_mention_surfaces',
                    'github_mentions_seen',
                    'github_mention_dedupe'
                 )",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rejected_tables, 0);
        assert!(has_col("github_surface_cursors", "project"));
        assert!(has_col("github_surface_cursors", "number"));
        assert!(has_col("github_surface_cursors", "scope_key"));
        assert!(has_col("github_surface_cursors", "last_comment_key"));
        assert!(has_col("github_surface_cursors", "last_comment_at"));
        assert!(!has_col("github_surface_cursors", "updated_at"));
    }

    #[test]
    fn version_50_consolidates_review_tables_and_drops_retired_inputs() {
        let mut conn = at_version_46("");
        // Bring through v47 and v48 explicitly, then seed retired rows and a
        // v49 github_mention row before migrating forward to v50.
        conn.execute_batch(
            "DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
             DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;
             CREATE TABLE worktree_submissions (
                 project TEXT NOT NULL, worktree TEXT NOT NULL, submission_id TEXT NOT NULL,
                 branch TEXT NOT NULL, head TEXT NOT NULL, session TEXT, submitted_at TEXT NOT NULL,
                 PRIMARY KEY (project, worktree)
             );
             CREATE INDEX worktree_submissions_project ON worktree_submissions (project);
             INSERT INTO review_asks VALUES ('demo', 'aaaa', 't3:s1', 'bbbb', 1, 'in-1', 'queued', NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
             INSERT INTO runtime_inputs (runtime, session, input_id, intent, content, state, kind, arrived_at)
             VALUES ('t3', 's1', 'in-ask', 'asap', 'ask', 'pending', 'review_ask', '2026-01-01T00:00:00Z'),
                    ('t3', 's1', 'in-verdict', 'asap', 'verdict', 'pending', 'verdict', '2026-01-01T00:00:00Z'),
                    ('t3', 's1', 'in-event', 'asap', 'event', 'pending', 'event', '2026-01-01T00:00:00Z');",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 48).unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();

        // Advance to v49 and seed a github_mention row with dispatch_command_id,
        // then run v50 migration to verify v49 rows survive untouched.
        {
            let tx = conn.transaction().unwrap();
            match _schema::SCHEMA.migrations[3] {
                Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                Migration::Step(step) => step(&tx).unwrap(),
                Migration::StepWithContext(step) => {
                    step(&tx, &StateMigrationContext::default()).unwrap()
                }
            }
            tx.pragma_update(None, "user_version", 49).unwrap();
            tx.execute(
                "INSERT INTO runtime_inputs (runtime, session, input_id, intent, content, state, kind, arrived_at, dispatch_command_id)
                 VALUES ('t3', 's1', 'in-mention', 'asap', 'mention body', 'pending', 'github_mention', '2026-01-01T00:00:05Z', 'cmd-77')",
                [],
            )
            .unwrap();
            tx.commit().unwrap();
        }

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        let review_asks_exists: u64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'review_asks'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(review_asks_exists, 0);

        let remaining: Vec<(String, Option<String>)> = conn
            .prepare("SELECT kind, dispatch_command_id FROM runtime_inputs ORDER BY input_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            remaining,
            vec![
                ("event".to_owned(), None),
                ("github_mention".to_owned(), Some("cmd-77".to_owned())),
            ]
        );

        let indexes: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index' AND name IN (
                    'review_settlements_stands', 'review_settlements_commit', 'review_versions_name', 'events_name_project'
                 ) ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            indexes,
            vec![
                "events_name_project",
                "review_settlements_commit",
                "review_settlements_stands",
                "review_versions_name"
            ]
        );

        // Unique standing constraint on (project, commit_id) WHERE standing = 'stands'.
        conn.execute(
            "INSERT INTO review_settlements (project, commit_id, standing, changed_at) VALUES ('demo', 'aaaa', 'stands', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO review_settlements (project, commit_id, standing, changed_at) VALUES ('demo', 'aaaa', 'stands', '2026-01-01T00:01:00Z')",
            [],
        );
        assert!(dup.is_err());
        // Non-standing row for same (project, commit_id) is allowed.
        conn.execute(
            "INSERT INTO review_settlements (project, commit_id, standing, changed_at) VALUES ('demo', 'aaaa', 'set_aside', '2026-01-01T00:02:00Z')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn version_50_migrates_mixed_runtime_input_group_leadership_without_stranding() {
        let mut conn = at_version_46("");
        conn.execute_batch(
            "DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
             DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;
             CREATE TABLE worktree_submissions (
                 project TEXT NOT NULL, worktree TEXT NOT NULL, submission_id TEXT NOT NULL,
                 branch TEXT NOT NULL, head TEXT NOT NULL, session TEXT, submitted_at TEXT NOT NULL,
                 PRIMARY KEY (project, worktree)
             );
             CREATE INDEX worktree_submissions_project ON worktree_submissions (project);
             -- Session s-selected: retired review_ask leads a selected waiting batch with two surviving rows.
             INSERT INTO runtime_inputs (
                 runtime, session, input_id, intent, content, state, kind, arrived_at,
                 group_id, selected_content, waiting, retry_blocked
             ) VALUES
                 ('t3', 's-selected', 'in-ask-1', 'asap', 'ask', 'selected', 'review_ask', '2026-01-01T00:00:00Z',
                  'in-ask-1', 'combined selected body', 1, 1),
                 ('t3', 's-selected', 'in-ev-1', 'asap', 'event 1', 'selected', 'event', '2026-01-01T00:00:01Z',
                  'in-ask-1', NULL, 0, 0),
                 ('t3', 's-selected', 'in-app-1', 'asap', 'approval 1', 'selected', 'approval', '2026-01-01T00:00:02Z',
                  'in-ask-1', NULL, 0, 0);
             -- Session s-accepted: retired verdict leads an accepted waiting batch with acceptance evidence.
             INSERT INTO runtime_inputs (
                 runtime, session, input_id, intent, content, state, kind, arrived_at,
                 group_id, selected_content, waiting, retry_blocked, accepted_at, evidence_source, evidence_at
             ) VALUES
                 ('t3', 's-accepted', 'in-verdict-1', 'asap', 'verdict', 'accepted', 'verdict', '2026-01-01T00:01:00Z',
                  'in-verdict-1', 'combined accepted body', 1, 0, '2026-01-01T00:01:05Z', 't3 adapter acceptance', '2026-01-01T00:01:05Z'),
                 ('t3', 's-accepted', 'in-ev-2', 'asap', 'event 2', 'accepted', 'event', '2026-01-01T00:01:01Z',
                  'in-verdict-1', NULL, 0, 0, NULL, NULL, NULL);
             -- Session s-entered: retired review_ask leads an entered watched run batch.
             INSERT INTO runtime_inputs (
                 runtime, session, input_id, intent, content, state, kind, arrived_at,
                 group_id, selected_content, waiting, entered_run, replayed_run, watch_run
             ) VALUES
                 ('t3', 's-entered', 'in-ask-2', 'asap', 'ask 2', 'entered', 'review_ask', '2026-01-01T00:02:00Z',
                  'in-ask-2', 'combined entered body', 0, 'run-42', 'run-41', 1),
                 ('t3', 's-entered', 'in-rec-1', 'asap', 'recovery 1', 'entered', 'recovery', '2026-01-01T00:02:01Z',
                  'in-ask-2', NULL, 0, NULL, NULL, 0);
             -- Session s-dangling: surviving accepted row whose group_id already pointed to a missing leader.
             INSERT INTO runtime_inputs (
                 runtime, session, input_id, intent, content, state, kind, arrived_at,
                 group_id, selected_content, waiting, retry_blocked
             ) VALUES
                 ('t3', 's-dangling', 'in-ev-3', 'asap', 'event 3', 'accepted', 'event', '2026-01-01T00:03:00Z',
                  'in-missing-leader', NULL, 0, 1);
             -- Session s-pure-retired: retired-only batch disappears cleanly.
             INSERT INTO runtime_inputs (
                 runtime, session, input_id, intent, content, state, kind, arrived_at,
                 group_id, selected_content, waiting
             ) VALUES
                 ('t3', 's-pure-retired', 'in-ask-only', 'asap', 'ask only', 'accepted', 'review_ask', '2026-01-01T00:04:00Z',
                  'in-ask-only', 'only ask', 1);",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 48).unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        let retired_left: u64 = conn
            .query_row(
                "SELECT count(*) FROM runtime_inputs WHERE kind IN ('review_ask', 'verdict')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(retired_left, 0);

        #[derive(Debug, PartialEq, Eq)]
        struct InputRow {
            input_id: String,
            state: String,
            group_id: Option<String>,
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
        let read_session = |session: &str| -> Vec<InputRow> {
            conn.prepare(
                "SELECT input_id, state, group_id, selected_content, waiting, retry_blocked,
                        accepted_at, evidence_source, evidence_at, entered_run, replayed_run, watch_run
                 FROM runtime_inputs WHERE session = ?1 ORDER BY rowid",
            )
            .unwrap()
            .query_map([session], |row| {
                Ok(InputRow {
                    input_id: row.get(0)?,
                    state: row.get(1)?,
                    group_id: row.get(2)?,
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
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
        };

        // s-selected: in-ev-1 became leader; in-app-1 kept its own input_id and points to in-ev-1.
        assert_eq!(
            read_session("s-selected"),
            vec![
                InputRow {
                    input_id: "in-ev-1".to_owned(),
                    state: "selected".to_owned(),
                    group_id: Some("in-ev-1".to_owned()),
                    selected_content: Some("combined selected body".to_owned()),
                    waiting: 1,
                    retry_blocked: 1,
                    accepted_at: None,
                    evidence_source: None,
                    evidence_at: None,
                    entered_run: None,
                    replayed_run: None,
                    watch_run: 1,
                },
                InputRow {
                    input_id: "in-app-1".to_owned(),
                    state: "selected".to_owned(),
                    group_id: Some("in-ev-1".to_owned()),
                    selected_content: None,
                    waiting: 0,
                    retry_blocked: 0,
                    accepted_at: None,
                    evidence_source: None,
                    evidence_at: None,
                    entered_run: None,
                    replayed_run: None,
                    watch_run: 1,
                },
            ]
        );

        // s-accepted: in-ev-2 inherited waiting=1, selected_content, and acceptance evidence.
        assert_eq!(
            read_session("s-accepted"),
            vec![InputRow {
                input_id: "in-ev-2".to_owned(),
                state: "accepted".to_owned(),
                group_id: Some("in-ev-2".to_owned()),
                selected_content: Some("combined accepted body".to_owned()),
                waiting: 1,
                retry_blocked: 0,
                accepted_at: Some("2026-01-01T00:01:05Z".to_owned()),
                evidence_source: Some("t3 adapter acceptance".to_owned()),
                evidence_at: Some("2026-01-01T00:01:05Z".to_owned()),
                entered_run: None,
                replayed_run: None,
                watch_run: 1,
            }]
        );

        // s-entered: in-rec-1 inherited selected_content, entered_run, replayed_run, and watch_run=1.
        assert_eq!(
            read_session("s-entered"),
            vec![InputRow {
                input_id: "in-rec-1".to_owned(),
                state: "entered".to_owned(),
                group_id: Some("in-rec-1".to_owned()),
                selected_content: Some("combined entered body".to_owned()),
                waiting: 0,
                retry_blocked: 0,
                accepted_at: None,
                evidence_source: None,
                evidence_at: None,
                entered_run: Some("run-42".to_owned()),
                replayed_run: Some("run-41".to_owned()),
                watch_run: 1,
            }]
        );

        // s-dangling: defensive sweep reset the orphaned active row to pending.
        assert_eq!(
            read_session("s-dangling"),
            vec![InputRow {
                input_id: "in-ev-3".to_owned(),
                state: "pending".to_owned(),
                group_id: None,
                selected_content: None,
                waiting: 0,
                retry_blocked: 0,
                accepted_at: None,
                evidence_source: None,
                evidence_at: None,
                entered_run: None,
                replayed_run: None,
                watch_run: 1,
            }]
        );

        // s-pure-retired: gone.
        assert!(read_session("s-pure-retired").is_empty());
    }

    /// A database brought cleanly to version 50, ready for v50 -> v51 golden
    /// fixture migration tests.
    fn at_version_50() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(_schema::SCHEMA.create).unwrap();
            let baseline = _schema::SCHEMA.baseline.get();
            for (index, migration) in _schema::SCHEMA.migrations.iter().enumerate() {
                let target_version = baseline + index as u32 + 1;
                if target_version > 50 {
                    break;
                }
                match migration {
                    Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                    Migration::Step(step) => step(&tx).unwrap(),
                    Migration::StepWithContext(step) => {
                        step(&tx, &StateMigrationContext::default()).unwrap()
                    }
                }
            }
            tx.pragma_update(None, "user_version", 50).unwrap();
            tx.commit().unwrap();
        }
        conn
    }

    #[test]
    fn version_51_backfills_turns_reconciles_watermarks_and_drops_retired_tables() {
        let mut conn = at_version_50();
        conn.execute_batch(
            "INSERT INTO connected_conversations (company, connector, conversation, semantic_key, session)
             VALUES ('acme', 'slack', 'C1', 'instrukt:conversation:acme:slack:C1', 't3:s1');

             -- Connector 1 (acme/slack): has unsettled received (written_us=200) + pending (written_us=300)
             -- alongside settled answered (written_us=100) and dispatched sent/failed rows, plus a newer
             -- legacy retained_until (900). Watermark must stay at min(unsettled) = 200.
             INSERT INTO conversation_messages (
                 company, connector, conversation, message, sender, sender_name, sender_email,
                 sender_is_admin, is_direct, written_us, written_at, arrived_at, state, text,
                 boundary, content, attempted_at, turn, turn_ended_at, dispatch_command_id,
                 observed_run_id, failed_turns, failure
             ) VALUES
                 ('acme', 'slack', 'C1', 'm-ans', 'U1', 'Alice', 'alice@acme.test',
                  1, 0, 100, '2026-01-01T00:00:00.000100Z', '2026-01-01T00:00:00Z', 'answered', 'secret body 1',
                  'bnd-1', 'framed-1', '2026-01-01T00:00:01Z', 'turn-1', '2026-01-01T00:00:05Z', 'cmd-1',
                  'run-1', 0, NULL),
                 ('acme', 'slack', 'C1', 'm-recv', 'U1', NULL, NULL,
                  0, 0, 200, '2026-01-01T00:00:00.000200Z', '2026-01-01T00:00:01Z', 'received', 'secret body 2',
                  NULL, NULL, NULL, NULL, NULL, NULL,
                  NULL, 0, NULL),
                 ('acme', 'slack', 'C1', 'm-sent', 'U2', 'Bob', 'bob@acme.test',
                  0, 1, 300, '2026-01-01T00:00:00.000300Z', '2026-01-01T00:00:02Z', 'sent', 'secret body 3',
                  'bnd-3', 'framed-3', '2026-01-01T00:00:03Z', NULL, NULL, 'cmd-3',
                  'run-3', 0, NULL),
                 ('acme', 'slack', 'C1', 'm-fail', 'U2', 'Bob', 'bob@acme.test',
                  0, 0, 400, '2026-01-01T00:00:00.000400Z', '2026-01-01T00:00:04Z', 'failed', 'secret body 4',
                  'bnd-4', 'framed-4', '2026-01-01T00:00:05Z', NULL, NULL, 'cmd-4',
                  NULL, 2, 'turn failed');

             INSERT INTO conversation_answers (
                 company, connector, conversation, turn, piece, text, posted_at, provider_post_id, source_message
             ) VALUES
                 ('acme', 'slack', 'C1', 'turn-1', 0, 'answer 1', '2026-01-01T00:00:04Z', 'ts-101', 'm-ans');

             -- Connector 2 (beta/slack): settled-only messages (max written_us=500), superseded failed row (written_us=1200),
             -- seed first_seen=450, and legacy retained_until=1500 -> watermark must be max(1200, 450, 1500) = 1500.
             INSERT INTO conversation_messages (
                 company, connector, conversation, message, written_us, written_at, arrived_at, state, text, superseded_at
             ) VALUES
                 ('beta', 'slack', 'C2', 'b1', 500, '2026-01-01T00:00:00.000500Z', '2026-01-01T00:00:01Z', 'answered', 'body', NULL),
                 ('beta', 'slack', 'C2', 'b2', 1200, '2026-01-01T00:00:00.001200Z', '2026-01-01T00:00:02Z', 'failed', 'body', '2026-01-01T00:00:03Z');
             INSERT INTO connector_read_back_seed (company, connector, first_seen)
             VALUES ('beta', 'slack', 450),
                    ('gamma', 'slack', 777);

             INSERT INTO conversation_relay (id, failure, updated_at) VALUES (1, 'old relay err', '2026-01-01T00:00:00Z');
             INSERT INTO conversation_refusals (company, connector, conversation, sender, reason, received_at)
             VALUES ('acme', 'slack', 'C1', 'U9', 'not_own', '2026-01-01T00:00:00Z');",
        )
        .unwrap();

        let mut legacy_watermarks = BTreeMap::new();
        legacy_watermarks.insert(("acme".to_owned(), "slack".to_owned()), 900);
        legacy_watermarks.insert(("beta".to_owned(), "slack".to_owned()), 1500);
        legacy_watermarks.insert(("delta".to_owned(), "slack".to_owned()), 2222);

        let compute_packet_ref = |content: &str, boundary: &str| -> Option<String> {
            Some(format!("pkt:{boundary}:{}", content.len()))
        };
        let ctx = StateMigrationContext {
            legacy_read_back_watermarks: legacy_watermarks,
            packet_ref: Some(&compute_packet_ref),
            ..Default::default()
        };

        migrate_with(&mut conn, Path::new(":memory:"), &ctx).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        // connected_conversations.turns_pruned defaults to 0.
        let turns_pruned: i64 = conn
            .query_row(
                "SELECT turns_pruned FROM connected_conversations WHERE company='acme' AND connector='slack' AND conversation='C1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(turns_pruned, 0);

        // All 7 retired tables are gone.
        let retired_left: u64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN (
                    'conversation_messages',
                    'conversation_context_receipts',
                    'conversation_answers',
                    'conversation_refusals',
                    'conversation_missed_identities',
                    'connector_read_back_seed',
                    'conversation_relay'
                 )",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retired_left, 0);

        // Watermarks reconciled accurately:
        // - acme/slack pinned at min(unsettled) = 200 despite legacy retained_until = 900
        // - beta/slack seeded at max(1200, 450, 1500) = 1500
        // - gamma/slack seeded from connector_read_back_seed = 777
        // - delta/slack seeded from legacy_read_back_watermarks = 2222
        let watermarks: Vec<(String, String, Option<i64>)> = conn
            .prepare("SELECT company, connector, watermark_us FROM connector_watermarks ORDER BY company, connector")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            watermarks,
            vec![
                ("acme".to_owned(), "slack".to_owned(), Some(200)),
                ("beta".to_owned(), "slack".to_owned(), Some(1500)),
                ("delta".to_owned(), "slack".to_owned(), Some(2222)),
                ("gamma".to_owned(), "slack".to_owned(), Some(777)),
            ]
        );

        // Dispatched/answered/failed rows backfilled into conversation_turns (un-dispatched m-recv omitted).
        #[derive(Debug, PartialEq, Eq)]
        struct TurnRow {
            message: String,
            dispatch_command_id: Option<String>,
            attempt_status: String,
            retry_count: i64,
            packet_ref: Option<String>,
            replied_at: Option<String>,
            provider_post_id: Option<String>,
            settled_at: Option<String>,
            failure: Option<String>,
        }
        let turns: Vec<TurnRow> = conn
            .prepare(
                "SELECT message, dispatch_command_id, attempt_status, retry_count, packet_ref,
                        replied_at, provider_post_id, settled_at, failure
                 FROM conversation_turns
                 WHERE company='acme' AND connector='slack' AND conversation='C1'
                 ORDER BY message",
            )
            .unwrap()
            .query_map([], |r| {
                Ok(TurnRow {
                    message: r.get(0)?,
                    dispatch_command_id: r.get(1)?,
                    attempt_status: r.get(2)?,
                    retry_count: r.get(3)?,
                    packet_ref: r.get(4)?,
                    replied_at: r.get(5)?,
                    provider_post_id: r.get(6)?,
                    settled_at: r.get(7)?,
                    failure: r.get(8)?,
                })
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            turns,
            vec![
                TurnRow {
                    message: "m-ans".to_owned(),
                    dispatch_command_id: Some("cmd-1".to_owned()),
                    attempt_status: "settled".to_owned(),
                    retry_count: 0,
                    packet_ref: Some("pkt:bnd-1:8".to_owned()),
                    replied_at: Some("2026-01-01T00:00:04Z".to_owned()),
                    provider_post_id: Some("ts-101".to_owned()),
                    settled_at: Some("2026-01-01T00:00:05Z".to_owned()),
                    failure: None,
                },
                TurnRow {
                    message: "m-fail".to_owned(),
                    dispatch_command_id: Some("cmd-4".to_owned()),
                    attempt_status: "retry_pending".to_owned(),
                    retry_count: 2,
                    packet_ref: Some("pkt:bnd-4:8".to_owned()),
                    replied_at: None,
                    provider_post_id: None,
                    settled_at: None,
                    failure: Some("turn failed".to_owned()),
                },
                TurnRow {
                    message: "m-sent".to_owned(),
                    dispatch_command_id: Some("cmd-3".to_owned()),
                    attempt_status: "dispatched".to_owned(),
                    retry_count: 0,
                    packet_ref: Some("pkt:bnd-3:8".to_owned()),
                    replied_at: None,
                    provider_post_id: None,
                    settled_at: None,
                    failure: None,
                },
            ]
        );

        // Idempotent re-open at v51 does not error or disturb watermarks.
        migrate_with(
            &mut conn,
            Path::new(":memory:"),
            &StateMigrationContext::default(),
        )
        .unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );
    }

    #[test]
    fn version_51_leaves_brand_new_connector_absent_from_watermarks() {
        let mut conn = at_version_50();
        migrate_with(
            &mut conn,
            Path::new(":memory:"),
            &StateMigrationContext::default(),
        )
        .unwrap();
        let count: u64 = conn
            .query_row("SELECT count(*) FROM connector_watermarks", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }

    /// A database brought cleanly to version 51, ready for v51 -> v52 golden
    /// fixture migration tests.
    fn at_version_51() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(_schema::SCHEMA.create).unwrap();
            let baseline = _schema::SCHEMA.baseline.get();
            for (index, migration) in _schema::SCHEMA.migrations.iter().enumerate() {
                let target_version = baseline + index as u32 + 1;
                if target_version > 51 {
                    break;
                }
                match migration {
                    Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                    Migration::Step(step) => step(&tx).unwrap(),
                    Migration::StepWithContext(step) => {
                        step(&tx, &StateMigrationContext::default()).unwrap()
                    }
                }
            }
            tx.pragma_update(None, "user_version", 51).unwrap();
            tx.commit().unwrap();
        }
        conn
    }

    /// A database brought cleanly to version 52, ready for v52 -> v53 golden
    /// fixture migration tests (`TQ-11`).
    fn at_version_52() -> Connection {
        let mut conn = at_version_51();
        {
            let tx = conn.transaction().unwrap();
            let baseline = _schema::SCHEMA.baseline.get();
            for (index, migration) in _schema::SCHEMA.migrations.iter().enumerate() {
                let target_version = baseline + index as u32 + 1;
                if target_version == 52 {
                    match migration {
                        Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                        Migration::Step(step) => step(&tx).unwrap(),
                        Migration::StepWithContext(step) => {
                            step(&tx, &StateMigrationContext::default()).unwrap()
                        }
                    }
                    tx.pragma_update(None, "user_version", 52).unwrap();
                }
            }
            tx.commit().unwrap();
        }
        conn
    }

    #[test]
    fn version_52_backfills_approval_source_action_and_adds_sign_off_reflected() {
        let mut conn = at_version_51();
        conn.execute_batch(
            "INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
             VALUES ('22222222222222222222222222222222', 'demo', 'pre-v52', 'feature', 'active',
                     '2026-12-01T00:00:00Z', '{\"person\":\"dev\"}', 1, 'skip', 1);
             INSERT INTO stamps (todo_id, sequence, fact, at, actor, model_provenance, evidence, source_comment_key)
             VALUES ('22222222222222222222222222222222', 1, 'approval', '2026-12-01T00:01:00Z',
                     '{\"github\":\"alice\"}', 'outside_session',
                     '{\"gate\":\"prd\",\"by\":\"human\",\"target\":\"sha256:aaa\",\"carried_from\":null,\"decision_words\":\"ok\",\"source_comment_url\":\"https://example.test/1\",\"writers\":[\"alice\"]}',
                     'issue-comment:101');
             INSERT INTO reflections (todo_id, issue_number, issue_id, pending, pull_closed)
             VALUES ('22222222222222222222222222222222', 12, 1200, 0, 0);",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        let evidence: String = conn
            .query_row(
                "SELECT evidence FROM stamps WHERE todo_id = '22222222222222222222222222222222' AND sequence = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&evidence).unwrap();
        assert!(parsed.as_object().unwrap().contains_key("source_action"));
        assert!(parsed["source_action"].is_null());

        let sign_off_reflected: i64 = conn
            .query_row(
                "SELECT sign_off_reflected FROM reflections WHERE todo_id = '22222222222222222222222222222222'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sign_off_reflected, 0);
    }

    #[test]
    fn version_53_adds_forge_agnostic_coreview_tables_preserving_v52_state() {
        let mut conn = at_version_52();
        conn.execute(
            "INSERT INTO review_settlements (project, commit_id, standing, cause, changed_at)
             VALUES ('demo', 'aaaa1111bbbb2222cccc3333dddd4444eeee5555', 'stands', NULL, '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        // Existing v52 rows survive untouched.
        let preserved: u64 = conn
            .query_row(
                "SELECT count(*) FROM review_settlements WHERE project = 'demo'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(preserved, 1);

        // All four co-review/surface tables exist with zero FKs to `todos` or `reflections`.
        for table in [
            "review_gates",
            "review_owner_approvals",
            "review_pull_heads",
            "github_surface_cursors",
        ] {
            let fk_count: u64 = conn
                .query_row(
                    &format!("SELECT count(*) FROM pragma_foreign_key_list('{table}')"),
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(fk_count, 0, "{table} must carry zero foreign keys");
        }

        // Enforce CHECK and UNIQUE constraints across the new tables.
        conn.execute(
            "INSERT INTO review_gates (project, pull_request, cause, asked_by, owner_actor, source_ref, head_commit, involved_at, todo_id)
             VALUES ('demo', 42, 'owner_involved', NULL, '{\"github\":\"alice\"}', 'pr-review:9', '1111', '2026-12-01T00:00:00Z', 'unlinked-todo-id')",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "INSERT INTO review_gates (project, pull_request, cause, asked_by, owner_actor, source_ref, head_commit, involved_at, todo_id)
                 VALUES ('demo', 43, 'invalid_cause', NULL, NULL, 'pr-review:10', '1111', '2026-12-01T00:00:00Z', NULL)",
                [],
            )
            .is_err()
        );

        conn.execute(
            "INSERT INTO review_owner_approvals (
                 project, pull_request, head_commit, owner_actor, source_kind,
                 source_ref, source_url, writers, decision_words, carried_from_head,
                 carried_by_session, recorded_at
             ) VALUES (
                 'demo', 42, '1111', '{\"github\":\"alice\"}', 'native_review',
                 'pr-review:9', 'https://github.com/o/r/pull/42#pullrequestreview-9', '[\"alice\"]', NULL, NULL,
                 NULL, '2026-12-01T00:00:00Z'
             )",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "INSERT INTO review_owner_approvals (
                     project, pull_request, head_commit, owner_actor, source_kind,
                     source_ref, source_url, writers, decision_words, carried_from_head,
                     carried_by_session, recorded_at
                 ) VALUES (
                     'demo', 42, '1111', '{\"github\":\"bob\"}', 'comment_words',
                     'issue-comment:11', NULL, '[\"bob\"]', 'lgtm', NULL,
                     NULL, '2026-12-01T00:01:00Z'
                 )",
                [],
            )
            .is_err(),
            "UNIQUE (project, pull_request, head_commit) must reject duplicate owner approval for same head"
        );

        conn.execute(
            "INSERT INTO review_pull_heads (project, pull_request, head_commit, todo_id, observed_at)
             VALUES ('demo', 42, '1111', 'unlinked-todo-id', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO github_surface_cursors (project, number, scope_key, last_comment_key, last_comment_at)
             VALUES ('demo', 42, 'review:surface:pr_reviews', 'pr-review:9', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
    }

    /// A database brought cleanly to version 53, ready for v53 -> v54 golden
    /// fixture migration tests (`TQ-11`).
    fn at_version_53() -> Connection {
        let mut conn = at_version_52();
        {
            let tx = conn.transaction().unwrap();
            let baseline = _schema::SCHEMA.baseline.get();
            for (index, migration) in _schema::SCHEMA.migrations.iter().enumerate() {
                let target_version = baseline + index as u32 + 1;
                if target_version == 53 {
                    match migration {
                        Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                        Migration::Step(step) => step(&tx).unwrap(),
                        Migration::StepWithContext(step) => {
                            step(&tx, &StateMigrationContext::default()).unwrap()
                        }
                    }
                    tx.pragma_update(None, "user_version", 53).unwrap();
                }
            }
            tx.commit().unwrap();
        }
        conn
    }

    #[test]
    fn version_54_adds_mcp_issuer_proof_columns_and_expires_open_and_exchanging_sign_ins() {
        let mut conn = at_version_53();
        conn.execute_batch(
            "INSERT INTO mcp_registrations
                 (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at)
             VALUES
                 ('00000000000000000000000000000001', 'acme', 'erp', NULL, 'https://id.example', 0, 'cid-1', NULL, NULL, 'https://ingress.example/hooks/inbound/sign-in/00000000000000000000000000000001', '2026-12-01T00:00:00Z', NULL);
             INSERT INTO mcp_sign_ins
                 (state_digest, company, person, server, return_id, resource, scopes, generation,
                  connector, conversation, message, recipient, code_verifier, nonce, link,
                  created_at, expires_at, state, closed_at)
             VALUES
                 ('open-digest', 'acme', 'a@example.com', 'erp', '00000000000000000000000000000001', 'https://erp.example/mcp', 'openid', 0,
                  'slack', 'D1', 'm1', 'U1', 'verifier-open', 'nonce-open', 'https://id.example/auth?state=open',
                  '2026-12-01T00:00:00Z', '2026-12-01T00:10:00Z', 'open', NULL),
                 ('exchanging-digest', 'acme', 'b@example.com', 'erp', '00000000000000000000000000000001', 'https://erp.example/mcp', 'openid', 0,
                  'slack', 'D2', 'm2', 'U2', 'verifier-exch', 'nonce-exch', 'https://id.example/auth?state=exch',
                  '2026-12-01T00:00:00Z', '2026-12-01T00:10:00Z', 'exchanging', NULL),
                 ('completed-digest', 'acme', 'c@example.com', 'erp', '00000000000000000000000000000001', 'https://erp.example/mcp', 'openid', 0,
                  'slack', 'D3', 'm3', 'U3', NULL, NULL, NULL,
                  '2026-12-01T00:00:00Z', '2026-12-01T00:10:00Z', 'completed', '2026-12-01T00:02:00Z');",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        // Existing dynamic registration survives with signed_return = NULL.
        let reg_signed: Option<i64> = conn
            .query_row(
                "SELECT signed_return FROM mcp_registrations WHERE return_id = '00000000000000000000000000000001'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(reg_signed, None);

        // Pre-migration open and exchanging sign-ins are closed as expired with secrets cleared.
        for digest in ["open-digest", "exchanging-digest"] {
            let (state, closed_at, verifier, nonce): (
                String,
                Option<String>,
                Option<String>,
                Option<String>,
            ) = conn
                .query_row(
                    "SELECT state, closed_at, code_verifier, nonce FROM mcp_sign_ins WHERE state_digest = ?1",
                    [digest],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
            assert_eq!(state, "expired", "{digest} must become expired");
            assert!(closed_at.is_some(), "{digest} must set closed_at");
            assert_eq!(verifier, None);
            assert_eq!(nonce, None);
        }

        // Pre-migration completed sign-in survives untouched.
        let (completed_state, completed_closed): (String, Option<String>) = conn
            .query_row(
                "SELECT state, closed_at FROM mcp_sign_ins WHERE state_digest = 'completed-digest'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(completed_state, "completed");
        assert_eq!(completed_closed.as_deref(), Some("2026-12-01T00:02:00Z"));

        // CHECK constraints reject invalid signed_return and issuer_proof values.
        assert!(
            conn.execute(
                "INSERT INTO mcp_registrations
                     (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at, signed_return)
                 VALUES
                     ('00000000000000000000000000000002', 'acme', 'crm', NULL, 'https://id.example', 0, 'cid-2', NULL, NULL, 'https://ingress.example/hooks/inbound/sign-in/00000000000000000000000000000002', '2026-12-01T00:00:00Z', NULL, 2)",
                [],
            )
            .is_err()
        );
        assert!(
            conn.execute(
                "INSERT INTO mcp_sign_ins
                     (state_digest, company, person, server, return_id, resource, scopes, generation,
                      connector, conversation, message, recipient, created_at, expires_at, state, issuer_proof)
                 VALUES
                     ('bad-proof', 'acme', 'd@example.com', 'erp', '00000000000000000000000000000001', 'https://erp.example/mcp', 'openid', 0,
                      'slack', 'D4', 'm4', 'U4', '2026-12-01T00:00:00Z', '2026-12-01T00:10:00Z', 'open', 'weak_fallback')",
                [],
            )
            .is_err()
        );
    }

    /// A database brought cleanly to version 54, ready for v54 -> v55 golden
    /// fixture migration tests (`TQ-11`).
    fn at_version_54() -> Connection {
        let mut conn = at_version_53();
        {
            let tx = conn.transaction().unwrap();
            let baseline = _schema::SCHEMA.baseline.get();
            for (index, migration) in _schema::SCHEMA.migrations.iter().enumerate() {
                let target_version = baseline + index as u32 + 1;
                if target_version == 54 {
                    match migration {
                        Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                        Migration::Step(step) => step(&tx).unwrap(),
                        Migration::StepWithContext(step) => {
                            step(&tx, &StateMigrationContext::default()).unwrap()
                        }
                    }
                    tx.pragma_update(None, "user_version", 54).unwrap();
                }
            }
            tx.commit().unwrap();
        }
        conn
    }

    #[test]
    fn version_55_adds_outside_calls_read_heads_publications_and_last_sweep_preserving_v54_state() {
        let mut conn = at_version_54();
        conn.execute_batch(
            "INSERT INTO wakeups (last_at) VALUES ('2026-12-08T10:00:00Z');
             INSERT INTO review_settlements (project, commit_id, standing, cause, changed_at)
             VALUES ('demo', 'aaaa1111bbbb2222cccc3333dddd4444eeee5555', 'stands', NULL, '2026-12-08T10:00:00Z');",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        let (last_at, last_sweep_at): (String, Option<String>) = conn
            .query_row("SELECT last_at, last_sweep_at FROM wakeups", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(last_at, "2026-12-08T10:00:00Z");
        assert!(last_sweep_at.is_none());

        let preserved_settlements: u64 = conn
            .query_row(
                "SELECT count(*) FROM review_settlements WHERE project = 'demo'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(preserved_settlements, 1);

        conn.execute(
            "INSERT INTO outside_call_counts (hour_utc, service, scope, resource, caller, charged, count)
             VALUES ('2026-12-08T10:00:00Z', 'github', 'https://api.github.com', 'core', 'runner.ci', 1, 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO outside_allowance_marks (service, scope, resource, reset_at, limit_total, remaining, trigger_caller, marked_at, notified_at)
             VALUES ('github', 'https://api.github.com', 'core', '2026-12-08T11:00:00Z', 5000, 900, 'runner.ci', '2026-12-08T10:45:00Z', NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO read_heads (project, subject_kind, subject_key, head, observed_at)
             VALUES ('demo', 'candidate', '', 'aaaa1111bbbb2222cccc3333dddd4444eeee5555', '2026-12-08T10:05:00Z')",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "INSERT INTO read_heads (project, subject_kind, subject_key, head, observed_at)
                 VALUES ('demo', 'unknown', '', 'aaaa1111bbbb2222cccc3333dddd4444eeee5555', '2026-12-08T10:05:00Z')",
                [],
            )
            .is_err()
        );
        conn.execute(
            "INSERT INTO review_publications (project, commit_id, destination_kind, pull_request, verdict, name, moment, status_state, status_description, review_url, written_at)
             VALUES ('demo', 'aaaa1111bbbb2222cccc3333dddd4444eeee5555', 'status', 0, 'approve', 'sha256:abc', '2026-12-08T10:00:00Z', 'success', 'approved', 'https://github.com/o/r/pull/1#pullrequestreview-9', '2026-12-08T10:01:00Z')",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "INSERT INTO review_publications (project, commit_id, destination_kind, pull_request, verdict, name, moment, status_state, status_description, review_url, written_at)
                 VALUES ('demo', 'aaaa1111bbbb2222cccc3333dddd4444eeee5555', 'other', 0, 'approve', 'sha256:abc', '2026-12-08T10:00:00Z', NULL, NULL, NULL, '2026-12-08T10:01:00Z')",
                [],
            )
            .is_err()
        );
    }

    /// A database brought cleanly to version 55, ready for v55 -> v56 golden
    /// fixture migration tests (`TQ-11`).
    fn at_version_55() -> Connection {
        let mut conn = at_version_54();
        {
            let tx = conn.transaction().unwrap();
            let baseline = _schema::SCHEMA.baseline.get();
            for (index, migration) in _schema::SCHEMA.migrations.iter().enumerate() {
                let target_version = baseline + index as u32 + 1;
                if target_version == 55 {
                    match migration {
                        Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                        Migration::Step(step) => step(&tx).unwrap(),
                        Migration::StepWithContext(step) => {
                            step(&tx, &StateMigrationContext::default()).unwrap()
                        }
                    }
                    tx.pragma_update(None, "user_version", 55).unwrap();
                }
            }
            tx.commit().unwrap();
        }
        conn
    }

    #[test]
    fn upgrading_preserves_the_original_assignment_and_retires_preferences_in_every_capture() {
        let mut db = at_version_55();
        db.execute_batch("PRAGMA user_version=56;
            INSERT INTO todos(id,project,slug,kind,status,created_at,created_by,revision,catch_up,agent,tier,schedule,sequence)
            VALUES('t','demo','daily','task','active','2030-01-01T00:00:00Z','human',4,'once','work','strong','cron:0 10 * * *',1);
            INSERT INTO runtime_bindings(runtime,semantic_key,kind,subject,session,checkout,accepted,request) VALUES('t3','k','task','k','t3:s','/p',0,'{}');
            INSERT INTO runtime_generations(runtime,semantic_key,generation,accepted) VALUES('t3','k',1,1);
            INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request) VALUES('p','example','platform',1,'k','/p','{}','{}');
            INSERT INTO procedure_generations VALUES('p',1,'k','t3:s','{}','{}','gone');
            INSERT INTO manual_standing_reservations(responsibility,token,caller,home,declaration,request,retry_allowed) VALUES('p','token','t3:c','platform','{}','{}',1);
            INSERT INTO connected_conversations(company,connector,conversation,semantic_key) VALUES('demo','chat','c','k');").unwrap();
        let mut capture = serde_json::json!({"preferences":[{"agent":"work","tier":"strong"}],"selection":{"model":"old","options":{"fastMode":true}},"observed_session":"t3:s","native_launch":{"command_id":"key"}});
        let tables = [
            "runtime_bindings",
            "runtime_generations",
            "procedure_responsibilities",
            "procedure_generations",
            "manual_standing_reservations",
            "connected_conversations",
        ];
        for table in tables {
            db.execute(
                &format!("UPDATE {table} SET request=?1"),
                [capture.to_string()],
            )
            .unwrap();
        }
        migrate(&mut db, Path::new(":memory:")).unwrap();
        let retired = capture
            .as_object_mut()
            .unwrap()
            .remove("preferences")
            .unwrap();
        capture["retired_preferences"] = retired;
        for table in tables {
            let raw: String = db
                .query_row(&format!("SELECT request FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&raw).unwrap(),
                capture
            );
        }
        let retained:bool=db.query_row("SELECT retired_agent='work' AND retired_tier='strong' AND schedule='cron:0 10 * * *' AND revision=4 FROM todos WHERE id='t'",[],|r|r.get(0)).unwrap();
        assert!(retained);
    }

    #[test]
    fn version_56_encrypts_credentials_skips_empty_db_preserves_valid_envelopes_and_fails_closed_on_missing_or_foreign_key()
     {
        let key = StateCredentialKey::try_from_hex(&hex::encode([0x55; 32])).unwrap();
        let foreign_key = StateCredentialKey::try_from_hex(&hex::encode([0x66; 32])).unwrap();

        // 1. Empty credential tables advance to v56 without requiring state_key.
        let mut empty = at_version_55();
        migrate(&mut empty, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&empty, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        // 2. Non-empty plaintext credentials fail closed without state_key, then
        //    succeed with state_key encrypting all four columns with valid AAD.
        let mut plain = at_version_55();
        plain
            .execute_batch(
                "INSERT INTO mcp_registrations (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at, signed_return)
                 VALUES ('ret-56', 'acme', 'drive', NULL, 'https://issuer.example', 0, 'cid', 'plain-dcr-secret', NULL, 'https://in.example/ret-56', '2026-12-09T00:00:00Z', NULL, 0);
                 INSERT INTO mcp_logins (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until)
                 VALUES ('acme', 'alice@example.com', 'drive', 'https://drive.example/mcp', 'sub:alice', 'ret-56', 'plain-access', NULL, 1, 'plain-refresh', 'openid', '2026-12-09T00:00:00Z', NULL, NULL);
                 INSERT INTO mcp_sign_ins (state_digest, company, person, server, return_id, resource, scopes, generation, connector, conversation, message, recipient, code_verifier, nonce, link, link_sent_at, created_at, expires_at, state, issuer_proof, issuer)
                 VALUES ('dig-56', 'acme', 'alice@example.com', 'drive', 'ret-56', 'https://drive.example/mcp', 'openid', 0, 'slack', 'D1', 'm1', 'UALICE', 'plain-verifier', NULL, NULL, '2026-12-09T00:00:01Z', '2026-12-09T00:00:00Z', '2099-01-01T00:00:00Z', 'open', 'named_return', 'https://issuer.example');",
            )
            .unwrap();

        let missing_err = migrate(&mut plain, Path::new(":memory:")).unwrap_err();
        insta::assert_snapshot!(
            missing_err,
            @"the state database at :memory: failed: migrating stored credentials to schema version 56 requires INSTRUKT_STATE_KEY in machine-local secrets.env"
        );
        assert_eq!(user_version(&plain, Path::new(":memory:")).unwrap(), 55);

        let ctx = StateMigrationContext {
            state_key: Some(&key),
            ..Default::default()
        };
        migrate_with(&mut plain, Path::new(":memory:"), &ctx).unwrap();
        assert_eq!(
            user_version(&plain, Path::new(":memory:")).unwrap(),
            schema_version()
        );
        let (enc_access, enc_refresh): (String, String) = plain
            .query_row(
                "SELECT access_token, refresh_token FROM mcp_logins WHERE company='acme'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let enc_secret: String = plain
            .query_row(
                "SELECT client_secret FROM mcp_registrations WHERE return_id='ret-56'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let enc_verifier: String = plain
            .query_row(
                "SELECT code_verifier FROM mcp_sign_ins WHERE state_digest='dig-56'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            key.decrypt(
                CredentialAad::McpLoginAccessToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                &enc_access
            )
            .unwrap(),
            "plain-access"
        );
        assert_eq!(
            key.decrypt(
                CredentialAad::McpLoginRefreshToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                &enc_refresh
            )
            .unwrap(),
            "plain-refresh"
        );
        assert_eq!(
            key.decrypt(
                CredentialAad::McpRegistrationClientSecret {
                    return_id: "ret-56",
                },
                &enc_secret
            )
            .unwrap(),
            "plain-dcr-secret"
        );
        assert_eq!(
            key.decrypt(
                CredentialAad::McpSignInCodeVerifier {
                    state_digest: "dig-56",
                },
                &enc_verifier
            )
            .unwrap(),
            "plain-verifier"
        );

        // 3. Restored encrypted v55 DB preserves existing valid envelopes with zero
        //    double-encryption under matching key, and fails closed under foreign key.
        plain
            .execute_batch(
                "CREATE TABLE withdrawal_intents (todo_id TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE, branch TEXT, branch_head TEXT, worktrees TEXT NOT NULL, workspace_path TEXT NOT NULL, workspace TEXT NOT NULL, branch_state TEXT NOT NULL DEFAULT 'pending', started_at TEXT NOT NULL);
        CREATE TABLE connector_states (company TEXT NOT NULL, connector TEXT NOT NULL, state TEXT NOT NULL, failure TEXT, updated_at TEXT NOT NULL, PRIMARY KEY (company, connector));
        ALTER TABLE connected_conversations ADD COLUMN needs_explicit_rollover INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE mcp_sign_ins ADD COLUMN link TEXT;
        ALTER TABLE mcp_sign_ins ADD COLUMN link_sent_at TEXT;
        ALTER TABLE mcp_sign_ins ADD COLUMN told_at TEXT;
        ALTER TABLE runtime_bindings DROP COLUMN last_start_attempt_at;
        CREATE TABLE poll_deferrals (project TEXT NOT NULL PRIMARY KEY, until TEXT NOT NULL, cause TEXT);
        CREATE TABLE runtime_key_locks (runtime TEXT NOT NULL, semantic_key TEXT NOT NULL, project TEXT, owner TEXT NOT NULL, acquired_at TEXT NOT NULL, PRIMARY KEY (runtime, semantic_key));
        DROP TABLE agent_availability;
        CREATE TABLE agent_availability (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
        CREATE TABLE agent_quota (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
        ALTER TABLE todos RENAME COLUMN retired_agent TO agent;
        ALTER TABLE todos RENAME COLUMN retired_tier TO tier;
        ALTER TABLE conversation_turns DROP COLUMN reply_reference;
        ALTER TABLE reflections DROP COLUMN native_issue;
        ALTER TABLE runtime_generations ADD COLUMN legacy_evidence TEXT;
        DROP TABLE github_surface_cursors;
        CREATE TABLE github_mention_cursors (
            todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
            scope_key TEXT NOT NULL, target_number INTEGER NOT NULL,
            last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL,
            PRIMARY KEY (todo_id, scope_key)
        );
        CREATE TABLE review_input_cursors (
            project TEXT NOT NULL, pull_request INTEGER NOT NULL, scope_key TEXT NOT NULL,
            last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL,
            PRIMARY KEY (project, pull_request, scope_key)
        );",
            )
            .unwrap();
        plain.pragma_update(None, "user_version", 55).unwrap();
        let foreign_ctx = StateMigrationContext {
            state_key: Some(&foreign_key),
            ..Default::default()
        };
        let foreign_err =
            migrate_with(&mut plain, Path::new(":memory:"), &foreign_ctx).unwrap_err();
        insta::assert_snapshot!(
            foreign_err,
            @"the state database at :memory: failed: stored credential mcp_logins.access_token in state/instrukt.db holds an enc:v1: envelope that failed verification under INSTRUKT_STATE_KEY (wrong key, tampered ciphertext, or mismatched context)"
        );
        assert_eq!(user_version(&plain, Path::new(":memory:")).unwrap(), 55);

        migrate_with(&mut plain, Path::new(":memory:"), &ctx).unwrap();
        assert_eq!(
            user_version(&plain, Path::new(":memory:")).unwrap(),
            schema_version()
        );
        let after_access: String = plain
            .query_row(
                "SELECT access_token FROM mcp_logins WHERE company='acme'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            after_access, enc_access,
            "v56 must preserve valid envelopes without double-encryption"
        );
    }

    #[test]
    fn reclaim_truncate_empties_wal_when_unblocked_and_fails_closed_when_reader_blocks_checkpoint()
    {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let store = Store::state(&home);
        let mut db =
            StoreDb::open_with_options(&store, SyncMode::Full, Duration::from_millis(50)).unwrap();
        db.write::<_, StoreError>(|tx| {
            tx.execute(
                "INSERT INTO wakeups (last_at) VALUES ('2026-12-09T00:00:00Z')",
                [],
            )
            .map_err(StoreError::sqlite(store.name, &store.file))?;
            Ok(())
        })
        .unwrap();

        // Hold an open pre-checkpoint read transaction on another connection so
        // PRAGMA wal_checkpoint(TRUNCATE) cannot reset the WAL within 50 ms.
        let reader = Connection::open(&store.file).unwrap();
        reader.execute_batch("BEGIN DEFERRED;").unwrap();
        let _: i64 = reader
            .query_row("SELECT count(*) FROM wakeups", [], |r| r.get(0))
            .unwrap();

        let blocked = db.reclaim_truncate().unwrap_err();
        assert!(matches!(blocked, StoreError::Invalid { .. }));
        drop(reader);

        // Once the reader closes, reclaim_truncate succeeds and empties the WAL.
        db.reclaim_truncate().unwrap();
        let wal = _snapshot::sidecar(&store.file, "-wal");
        let wal_len = std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
        assert_eq!(wal_len, 0);
    }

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
        let mut conn = at_version_55();
        let path = Path::new(":memory:");
        let store = Store {
            file: path.to_path_buf(),
            ..Store::state(&Home::at_user_home(PathBuf::from("/")))
        };
        let refused = migrate_store(
            &mut conn,
            &store,
            Behind::Refuse,
            &StateMigrationContext::default(),
        );
        assert!(
            matches!(
                refused,
                Err(StoreError::Behind { found, known, .. })
                    if found == 55 && known == schema_version()
            ),
            "ordinary writer must refuse a behind store instead of migrating it: {refused:?}"
        );
        assert_eq!(user_version(&conn, path).unwrap(), 55);
    }

    fn at_version_58() -> Connection {
        let mut conn = at_version_55();
        {
            let tx = conn.transaction().unwrap();
            let baseline = _schema::SCHEMA.baseline.get();
            for (index, migration) in _schema::SCHEMA.migrations.iter().enumerate() {
                let target_version = baseline + index as u32 + 1;
                if (56..=58).contains(&target_version) {
                    match migration {
                        Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                        Migration::Step(step) => step(&tx).unwrap(),
                        Migration::StepWithContext(step) => {
                            step(&tx, &StateMigrationContext::default()).unwrap()
                        }
                    }
                    tx.pragma_update(None, "user_version", target_version)
                        .unwrap();
                }
            }
            tx.commit().unwrap();
        }
        conn
    }

    #[test]
    fn version_59_adds_nullable_reply_reference_preserving_pending_settled_and_slack_rows() {
        let mut conn = at_version_58();
        assert_eq!(user_version(&conn, Path::new(":memory:")).unwrap(), 58);

        // Populate v58 with pending (dispatched + retry_pending), settled, and Slack rows.
        conn.execute_batch(
            "INSERT INTO connected_conversations (company, connector, conversation, semantic_key, session)
             VALUES ('acme', 'slack', 'C1/1700.1', 'instrukt:conversation:acme:slack:C1%2F1700.1', 't3:s1');
             INSERT INTO conversation_turns (
                 company, connector, conversation, message, sender, sender_name, sender_email,
                 sender_is_admin, is_direct, attempt_status, retry_count, dispatch_command_id,
                 observed_run_id, boundary, packet_ref, replied_at, provider_post_id,
                 settled_at, failure, updated_at
             ) VALUES
                 ('acme', 'slack', 'C1/1700.1', '1700.1', 'U1', 'Alice', 'alice@acme.test',
                  1, 0, 'settled', 0, 'cmd-1', 'run-1', 'bnd-1', 'pkt-1',
                  '2026-11-20T10:01:00Z', '1700.2', '2026-11-20T10:01:05Z', NULL, '2026-11-20T10:01:05Z'),
                 ('acme', 'slack', 'C1/1700.1', '1700.3', 'U2', 'Bob', 'bob@acme.test',
                  0, 0, 'dispatched', 0, 'cmd-2', 'run-2', 'bnd-2', 'pkt-2',
                  NULL, NULL, NULL, NULL, '2026-11-20T10:02:00Z'),
                 ('acme', 'slack', 'C2', '1700.4', 'U3', NULL, NULL,
                  0, 1, 'retry_pending', 1, NULL, NULL, NULL, NULL,
                  NULL, NULL, NULL, 'provider busy', '2026-11-20T10:03:00Z');",
        )
        .unwrap();

        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );

        let rows: Vec<(String, String, String, Option<String>)> = conn
            .prepare(
                "SELECT conversation, message, attempt_status, reply_reference
                 FROM conversation_turns
                 ORDER BY message",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                ("C1/1700.1".into(), "1700.1".into(), "settled".into(), None),
                (
                    "C1/1700.1".into(),
                    "1700.3".into(),
                    "dispatched".into(),
                    None
                ),
                ("C2".into(), "1700.4".into(), "retry_pending".into(), None),
            ]
        );

        // Post-migration rows can carry a reply_reference or leave it NULL.
        conn.execute(
            "INSERT INTO conversation_turns (
                 company, connector, conversation, message, sender, is_direct,
                 attempt_status, retry_count, reply_reference, updated_at
             ) VALUES ('acme', 'teams', 'push:abc:19:chat', 'm-1', 'oid-1', 1, 'dispatched', 0, '{\"v\":1}', '2026-11-20T10:04:00Z')",
            [],
        )
        .unwrap();
        let stored: Option<String> = conn
            .query_row(
                "SELECT reply_reference FROM conversation_turns WHERE message='m-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored.as_deref(), Some("{\"v\":1}"));
    }

    fn at_version_62() -> Connection {
        let mut conn = at_version_58();
        {
            let tx = conn.transaction().unwrap();
            let baseline = _schema::SCHEMA.baseline.get();
            for (index, migration) in _schema::SCHEMA.migrations.iter().enumerate() {
                let target_version = baseline + index as u32 + 1;
                if (59..=62).contains(&target_version) {
                    match migration {
                        Migration::Sql(script) => tx.execute_batch(script).unwrap(),
                        Migration::Step(step) => step(&tx).unwrap(),
                        Migration::StepWithContext(step) => {
                            step(&tx, &StateMigrationContext::default()).unwrap()
                        }
                    }
                    tx.pragma_update(None, "user_version", target_version)
                        .unwrap();
                }
            }
            tx.commit().unwrap();
        }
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
                Migration::StepWithContext(run) => {
                    run(&tx, &StateMigrationContext::default()).unwrap();
                }
            }
            tx.pragma_update(None, "user_version", version).unwrap();
            tx.commit().unwrap();
        }
        conn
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
                Migration::StepWithContext(run) => {
                    run(&tx, &StateMigrationContext::default()).unwrap();
                }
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

        // Idempotent re-open at v65.
        migrate(&mut conn, Path::new(":memory:")).unwrap();
        assert_eq!(
            user_version(&conn, Path::new(":memory:")).unwrap(),
            schema_version()
        );
    }
}
