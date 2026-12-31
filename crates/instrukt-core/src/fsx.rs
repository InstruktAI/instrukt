//! Filesystem effects every context shares: whole-file atomic writes,
//! advisory locks, and the write fence every write passes.
//!
//! A write either lands completely or not at all — readers never see a
//! partly written file. A lock is held for the lifetime of its guard and
//! released by the operating system if the process dies.
//!
//! Every file operation instrukt makes itself goes through this module, which
//! admits it at the write fence first (`_fence`); the workspace's clippy
//! configuration disallows the standard library's writing operations, and
//! SQLite's opens, everywhere else. The logger is admitted where it is
//! initialised ([`admit`]).

mod _fence;

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use _fence::{
    EXIT as FENCE_EXIT, RECORD as FENCE_RECORD, RECORD_ENTRY as FENCE_RECORD_ENTRY,
    RecordUnavailable as FenceRecordUnavailable, Refusal as FenceRefusal, Setting as FenceSetting,
    VARIABLE as FENCE_VARIABLE,
};

/// Fences the locations the startup environment names in
/// [`FENCE_VARIABLE`], together with the automatic development-build fence on
/// `$HOME/.instrukt` and `$HOME/.local/bin/instrukt` for non-release builds,
/// for the rest of this process. Called once, first, by the binary; a record
/// it names that cannot be opened stops the binary before it does anything.
pub fn fence(env: &crate::config::Env) -> Result<(), FenceRecordUnavailable> {
    let dev_roots = dev_build_fence_roots(crate::BUILD, env);
    _fence::install_with_dev_roots(&env.write_fence(), &dev_roots)
}

fn dev_build_fence_roots(build: crate::BuildIdentity, env: &crate::config::Env) -> Vec<PathBuf> {
    if build == crate::BuildIdentity::Release {
        return Vec::new();
    }
    let Some(home) = env.get("HOME").filter(|value| !value.is_empty()) else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        return Vec::new();
    }
    vec![
        home.join(crate::home::HOME_DIR_NAME),
        home.join(".local").join("bin").join("instrukt"),
    ]
}

/// Whether `candidate` itself or what it resolves to (following symbolic links,
/// resolving existing ancestors, and accounting for case-folding volumes) lies
/// at or under `root`.
pub(crate) fn path_under(candidate: &Path, root: &Path) -> bool {
    _fence::path_under(candidate, root)
}

/// Whether this process refused a write at its fence: the binary then ends
/// with [`FENCE_EXIT`], whatever the refused operation's caller did.
pub fn fence_refused() -> bool {
    _fence::refused()
}

/// Whether `error`, or an error it carries, is a refusal at the fence.
pub fn is_fence_refusal(error: &(dyn std::error::Error + 'static)) -> bool {
    _fence::is_refusal(error)
}

/// Admits a write to `path` that a library makes itself, before calling it.
pub fn admit(path: &Path) -> io::Result<()> {
    _fence::admit(path)
}

/// Whether a fence is installed: without one, admission does nothing, so
/// a caller need not even work out what it would admit.
pub fn fence_active() -> bool {
    _fence::active()
}

/// [`std::fs::write`], admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    _fence::admit(path.as_ref())?;
    std::fs::write(path, contents)
}

/// [`std::fs::create_dir_all`], admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    _fence::admit(path.as_ref())?;
    std::fs::create_dir_all(path)
}

/// [`std::fs::remove_file`], admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    _fence::admit(path.as_ref())?;
    std::fs::remove_file(path)
}

/// [`std::fs::remove_dir`], admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn remove_dir(path: impl AsRef<Path>) -> io::Result<()> {
    _fence::admit(path.as_ref())?;
    std::fs::remove_dir(path)
}

/// [`std::fs::remove_dir_all`], admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    _fence::admit(path.as_ref())?;
    std::fs::remove_dir_all(path)
}

/// [`std::os::unix::fs::symlink`], admitted at the fence where the link is
/// made.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn symlink(points_to: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
    _fence::admit(link.as_ref())?;
    std::os::unix::fs::symlink(points_to, link)
}

/// [`std::fs::rename`], admitted at the fence on both ends.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    _fence::admit(from.as_ref())?;
    _fence::admit(to.as_ref())?;
    std::fs::rename(from, to)
}

/// [`std::fs::set_permissions`], admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn set_permissions(
    path: impl AsRef<Path>,
    permissions: std::fs::Permissions,
) -> io::Result<()> {
    _fence::admit(path.as_ref())?;
    std::fs::set_permissions(path, permissions)
}

/// [`File::create`], admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn create(path: impl AsRef<Path>) -> io::Result<File> {
    _fence::admit(path.as_ref())?;
    File::create(path)
}

/// Opens `path` with `options`, admitted at the fence. Reading alone needs
/// no admission: [`File::open`] reads.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn open(options: &OpenOptions, path: impl AsRef<Path>) -> io::Result<File> {
    _fence::admit(path.as_ref())?;
    options.open(path)
}

/// A named temporary file in `dir`, admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn temp_file_in(dir: impl AsRef<Path>) -> io::Result<tempfile::NamedTempFile> {
    _fence::admit(dir.as_ref())?;
    tempfile::NamedTempFile::new_in(dir)
}

/// Puts `temp` in `path`'s place, admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn persist(
    temp: tempfile::NamedTempFile,
    path: impl AsRef<Path>,
) -> Result<File, tempfile::PersistError> {
    if let Err(error) = _fence::admit(path.as_ref()) {
        return Err(tempfile::PersistError { error, file: temp });
    }
    temp.persist(path)
}

/// Puts `temp` at `path` unless something is there, admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn persist_noclobber(
    temp: tempfile::NamedTempFile,
    path: impl AsRef<Path>,
) -> Result<File, tempfile::PersistError> {
    if let Err(error) = _fence::admit(path.as_ref()) {
        return Err(tempfile::PersistError { error, file: temp });
    }
    temp.persist_noclobber(path)
}

/// A temporary directory `builder` makes in `dir`, admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn temp_dir_in(
    builder: &tempfile::Builder<'_, '_>,
    dir: impl AsRef<Path>,
) -> io::Result<tempfile::TempDir> {
    _fence::admit(dir.as_ref())?;
    builder.tempdir_in(dir)
}

/// A temporary directory `builder` makes in the system's temporary
/// directory, admitted at the fence.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn temp_dir(builder: &tempfile::Builder<'_, '_>) -> io::Result<tempfile::TempDir> {
    if _fence::active() {
        _fence::admit(&std::env::temp_dir())?;
    }
    builder.tempdir()
}

/// Opens the SQLite database at `path` with `flags`, admitted at the fence
/// by what the open can touch: write-capable opens admit the database and its
/// journal/WAL/SHM sidecars; read-only opens conservatively admit the WAL and
/// SHM sidecars (without opening an external file descriptor on the database,
/// which would release POSIX advisory locks held by SQLite connections).
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn open_database(
    path: impl AsRef<Path>,
    flags: rusqlite::OpenFlags,
) -> rusqlite::Result<rusqlite::Connection> {
    admit_database(path.as_ref(), flags)?;
    rusqlite::Connection::open_with_flags(path, flags)
}

/// Opens the SQLite database at `path` through a `file:` URI carrying
/// `query`, admitted as [`open_database`] admits it.
#[allow(clippy::disallowed_methods, reason = "admitted at the fence")]
pub fn open_database_uri(
    path: &Path,
    query: &str,
    flags: rusqlite::OpenFlags,
) -> rusqlite::Result<rusqlite::Connection> {
    let mut uri = url::Url::from_file_path(path)
        .map_err(|()| rusqlite::Error::InvalidPath(path.to_path_buf()))?;
    uri.set_query(Some(query));
    admit_database(path, flags)?;
    rusqlite::Connection::open_with_flags(
        uri.as_str(),
        flags | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
}

/// Admits what opening the database at `path` with `flags` can write.
/// SQLite follows a final symbolic link and keeps its side files beside the
/// file it reaches, so their names are derived from the resolved path.
/// Without a fence installed, nothing is resolved or read.
fn admit_database(path: &Path, flags: rusqlite::OpenFlags) -> rusqlite::Result<()> {
    if !_fence::active() {
        return Ok(());
    }
    let real = _fence::resolved_path(path);
    let sidecar = |suffix: &str| {
        let mut name = real.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let writes = flags.intersects(
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE,
    );
    let wal = sidecar("-wal");
    let shm = sidecar("-shm");
    let mut touched = Vec::with_capacity(4);
    if writes {
        touched.extend([path.to_path_buf(), sidecar("-journal"), wal, shm]);
    } else if (_fence::is_fenced(&wal) || _fence::is_fenced(&shm))
        && keeps_write_ahead_log(&real, &wal)
    {
        // Only inspect the header when the target actually lies inside a fenced
        // root (never for live non-fenced databases, avoiding POSIX lock drops).
        touched.extend([wal, shm]);
    }
    for file in touched {
        _fence::admit(&file).map_err(|error| {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_PERM),
                Some(error.to_string()),
            )
        })?;
    }
    Ok(())
}

/// Whether the database at `path` keeps a write-ahead log: its header says
/// so, or a log is already beside it.
fn keeps_write_ahead_log(path: &Path, wal: &Path) -> bool {
    use std::io::Read as _;
    let mut header = [0_u8; 20];
    let declared = File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .is_ok_and(|()| header[18] == 2 || header[19] == 2);
    declared || wal.exists()
}

/// A filesystem effect failed; names the path it concerned.
#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("cannot write {path}: {source}")]
    Write { path: PathBuf, source: io::Error },
    #[error("cannot read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("{} is a symbolic link or escapes its owning root", path.display())]
    Unconfined { path: PathBuf },
    #[error("cannot lock {path}: {source}")]
    Lock { path: PathBuf, source: io::Error },
    #[error("{path} is held by another instrukt process; gave up after {} s", crate::process::whole_seconds(*waited))]
    LockTimeout { path: PathBuf, waited: Duration },
    #[error("{path} has no parent directory")]
    NoParent { path: PathBuf },
}

/// The path `root/rel` with `root` resolved and every component of `rel` —
/// including the leaf — confined below `root`.
///
/// Refused when `root` is a dangling symbolic link, when `rel` contains any
/// non-normal component (`.`, `..`, root or prefix), or when any existing
/// component below `root` (including the leaf itself) is a symbolic link.
/// A `root` that itself resolves through a symbolic link to an existing
/// directory (for example a symlinked `INSTRUKT_HOME` or `state/`) is
/// accepted once resolved.
pub fn confined(root: &Path, rel: &Path) -> Result<PathBuf, FsError> {
    let base = match root.canonicalize() {
        Ok(base) => base,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            match std::fs::symlink_metadata(root) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(FsError::Unconfined {
                        path: root.to_path_buf(),
                    });
                }
                Ok(_) => root.to_path_buf(),
                Err(meta_err) if meta_err.kind() == io::ErrorKind::NotFound => root.to_path_buf(),
                Err(source) => {
                    return Err(FsError::Read {
                        path: root.to_path_buf(),
                        source,
                    });
                }
            }
        }
        Err(source) => {
            return Err(FsError::Read {
                path: root.to_path_buf(),
                source,
            });
        }
    };
    let mut path = base;
    let mut exists = true;
    for component in rel.components() {
        let std::path::Component::Normal(part) = component else {
            return Err(FsError::Unconfined {
                path: root.join(rel),
            });
        };
        path.push(part);
        if !exists {
            continue;
        }
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(FsError::Unconfined { path }),
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => exists = false,
            Err(source) => return Err(FsError::Read { path, source }),
        }
    }
    Ok(path)
}

/// Whether a directory at `path` (or the nearest existing ancestor when `path`
/// does not exist yet) is writable and searchable, asked of the file system
/// with `access(2)` alone without opening a descriptor or creating directories.
pub fn dir_writable(path: &Path) -> bool {
    use rustix::fs::{Access, access};
    let folder = Access::WRITE_OK | Access::EXEC_OK;
    let mut at = Some(path);
    while let Some(dir) = at {
        if dir.exists() {
            return dir.is_dir() && access(dir, folder).is_ok();
        }
        at = dir.parent();
    }
    false
}

/// Writes `contents` to `path` atomically: a temporary file in the same
/// directory, flushed and synced, renamed over the target. Creates missing
/// parent directories.
pub fn atomic_write(path: &Path, contents: &[u8]) -> Result<(), FsError> {
    let parent = path.parent().ok_or_else(|| FsError::NoParent {
        path: path.to_path_buf(),
    })?;
    let wrap = |source: io::Error| FsError::Write {
        path: path.to_path_buf(),
        source,
    };
    create_dir_all(parent).map_err(wrap)?;
    let mut temp = temp_file_in(parent).map_err(wrap)?;
    temp.write_all(contents).map_err(wrap)?;
    temp.as_file().sync_all().map_err(wrap)?;
    persist(temp, path).map_err(|err| wrap(err.error))?;
    Ok(())
}

/// Writes `contents` to `path` atomically, as [`atomic_write`] does, with
/// `permissions` set on the file before it takes the target's place — so a
/// reader never sees the new content under other permissions (an executable
/// hook file stays executable throughout).
pub fn atomic_write_with_permissions(
    path: &Path,
    contents: &[u8],
    permissions: std::fs::Permissions,
) -> Result<(), FsError> {
    let parent = path.parent().ok_or_else(|| FsError::NoParent {
        path: path.to_path_buf(),
    })?;
    let wrap = |source: io::Error| FsError::Write {
        path: path.to_path_buf(),
        source,
    };
    create_dir_all(parent).map_err(wrap)?;
    let mut temp = temp_file_in(parent).map_err(wrap)?;
    temp.write_all(contents).map_err(wrap)?;
    temp.as_file().set_permissions(permissions).map_err(wrap)?;
    temp.as_file().sync_all().map_err(wrap)?;
    persist(temp, path).map_err(|err| wrap(err.error))?;
    Ok(())
}

/// An exclusive advisory lock on a lock file, held until dropped.
#[derive(Debug)]
pub struct LockGuard {
    // Held only for its lock, which dropping the guard releases ([`release`]).
    _file: File,
    path: PathBuf,
}

impl LockGuard {
    /// Takes the exclusive lock on `path`, waiting at most `timeout` for a
    /// holder to release it; a lock still held then is a
    /// [`FsError::LockTimeout`]. Creates the lock file and its parent
    /// directories when missing.
    pub fn acquire(path: &Path, timeout: Duration) -> Result<Self, FsError> {
        wait_for(path, timeout, || Self::try_acquire(path))
    }

    /// Takes the exclusive lock on `path` if nobody holds it; `Ok(None)`
    /// when another process (or guard) holds it.
    pub fn try_acquire(path: &Path) -> Result<Option<Self>, FsError> {
        let file = open_lock_file(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self {
                _file: file,
                path: path.to_path_buf(),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(FsError::Lock {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Takes the exclusive lock on `path`, waiting for as long as another
    /// holder keeps it; the operating system grants it as that holder lets go.
    pub fn wait(path: &Path) -> Result<Self, FsError> {
        let file = open_lock_file(path)?;
        file.lock().map_err(|source| FsError::Lock {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(Self {
            _file: file,
            path: path.to_path_buf(),
        })
    }

    /// The open lock file, for a holder that records itself in it.
    pub fn file(&self) -> &File {
        &self._file
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        release(&self._file, &self.path);
    }
}

/// A shared advisory lock on a lock file, held until dropped. Any number
/// of shared guards coexist; none coexists with a [`LockGuard`] on the same
/// file.
#[derive(Debug)]
pub struct SharedLockGuard {
    // Held only for its lock, which dropping the guard releases ([`release`]).
    _file: File,
    path: PathBuf,
}

impl SharedLockGuard {
    /// Takes a shared lock on `path`, waiting at most `timeout` for an
    /// exclusive holder to release it; still held then is a
    /// [`FsError::LockTimeout`]. Creates the lock file and its parent
    /// directories when missing.
    pub fn acquire(path: &Path, timeout: Duration) -> Result<Self, FsError> {
        wait_for(path, timeout, || Self::try_acquire(path))
    }

    /// Takes a shared lock on `path` unless an exclusive guard holds it;
    /// `Ok(None)` when one does.
    pub fn try_acquire(path: &Path) -> Result<Option<Self>, FsError> {
        let file = open_lock_file(path)?;
        match file.try_lock_shared() {
            Ok(()) => Ok(Some(Self {
                _file: file,
                path: path.to_path_buf(),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(FsError::Lock {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SharedLockGuard {
    fn drop(&mut self) {
        release(&self._file, &self.path);
    }
}

/// Releases the lock `file` holds, at once. The lock belongs to the open
/// file description, which a child another thread is starting shares
/// through its copy of the descriptor until it execs; closing only this
/// descriptor would leave the lock held for that child's lifetime, while
/// unlocking releases it for every copy. A failed unlock leaves the lock to
/// go when the last copy closes.
fn release(file: &File, path: &Path) {
    if let Err(error) = file.unlock() {
        tracing::warn!(event = "lock_release_failed", path = %path.display(), error = %error);
    }
}

/// Retries `attempt` with backoff until it yields a guard or `timeout` has
/// passed. The wait uses monotonic real time, as process limits do.
fn wait_for<G>(
    path: &Path,
    timeout: Duration,
    attempt: impl Fn() -> Result<Option<G>, FsError>,
) -> Result<G, FsError> {
    let started = Instant::now();
    let limit = crate::process::Limit::start(timeout);
    let mut pause = Duration::from_millis(5);
    loop {
        match limit.judge(attempt()?) {
            crate::process::Look::Ended(guard) => return Ok(guard),
            crate::process::Look::Passed => {
                return Err(FsError::LockTimeout {
                    path: path.to_path_buf(),
                    waited: started.elapsed(),
                });
            }
            crate::process::Look::Running => {}
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(200));
    }
}

fn open_lock_file(path: &Path) -> Result<File, FsError> {
    let wrap = |source: io::Error| FsError::Lock {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path.parent() {
        create_dir_all(parent).map_err(wrap)?;
    }
    open(
        OpenOptions::new().create(true).truncate(false).write(true),
        path,
    )
    .map_err(wrap)
}

/// Formats a `walkdir::Error` including its underlying OS I/O cause.
///
/// `walkdir` 3's `Display` implementation omits the underlying `io::Error`,
/// so callers rendering a walk failure as text format the cause explicitly.
pub(crate) fn walk_error_message(err: &walkdir::Error) -> String {
    match err.io_error() {
        Some(io) => format!("{err}: {io}"),
        None => err.to_string(),
    }
}

/// Converts a `walkdir::Error` into an `io::Error` preserving both its
/// `io::ErrorKind` and full display text (failing path and underlying OS
/// cause, or symlink loop description).
pub(crate) fn walk_error_into_io(err: walkdir::Error) -> io::Error {
    let kind = err.io_error().map_or(io::ErrorKind::Other, io::Error::kind);
    io::Error::new(kind, walk_error_message(&err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_creates_parents_and_replaces_whole_content() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a/b/file.yaml");
        atomic_write(&target, b"first version, long").unwrap();
        atomic_write(&target, b"second").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "second");
        let leftovers: Vec<_> = std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .collect();
        assert_eq!(leftovers.len(), 1, "no temporary file stays behind");
    }

    #[test]
    fn a_held_lock_is_not_taken_twice_and_frees_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("locks/docs.lock");
        let held = LockGuard::acquire(&lock, Duration::from_secs(1)).unwrap();
        assert!(LockGuard::try_acquire(&lock).unwrap().is_none());
        let refused = LockGuard::acquire(&lock, Duration::from_millis(50));
        assert!(
            matches!(refused, Err(FsError::LockTimeout { .. })),
            "{refused:?}"
        );
        drop(held);
        assert!(LockGuard::try_acquire(&lock).unwrap().is_some());
    }

    #[test]
    fn a_dropped_lock_is_free_at_once_while_other_threads_start_programs() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("locks/key.lock");
        let stop = Arc::new(AtomicBool::new(false));
        // Each route std takes to start a program: `posix_spawn` for a
        // program named by path, `fork` and `exec` once `PATH` is changed.
        let starters: Vec<_> = [false, true]
            .into_iter()
            .map(|forks| {
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let mut command = if forks {
                            let mut command = std::process::Command::new("true");
                            command.env("PATH", "/usr/bin:/bin");
                            command
                        } else {
                            std::process::Command::new("/usr/bin/true")
                        };
                        command.status().unwrap();
                    }
                })
            })
            .collect();
        let refused = (0..300)
            .filter(|_| {
                let held = LockGuard::acquire(&lock, Duration::from_secs(5)).unwrap();
                std::thread::sleep(Duration::from_micros(300));
                drop(held);
                LockGuard::try_acquire(&lock).unwrap().is_none()
            })
            .count();
        stop.store(true, Ordering::Relaxed);
        for starter in starters {
            starter.join().unwrap();
        }
        assert_eq!(refused, 0, "a released lock was still held");
    }

    #[test]
    fn shared_locks_coexist_and_exclude_the_exclusive_one() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("store/.prune.lock");
        let first = SharedLockGuard::acquire(&lock, Duration::from_secs(1)).unwrap();
        let second = SharedLockGuard::try_acquire(&lock).unwrap();
        assert!(second.is_some());
        assert!(LockGuard::try_acquire(&lock).unwrap().is_none());
        drop(first);
        drop(second);
        let held = LockGuard::acquire(&lock, Duration::from_secs(5)).unwrap();
        let refused = SharedLockGuard::acquire(&lock, Duration::from_millis(50));
        assert!(
            matches!(refused, Err(FsError::LockTimeout { .. })),
            "{refused:?}"
        );
        drop(held);
        assert!(SharedLockGuard::acquire(&lock, Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn confined_enforces_root_resolution_and_leaf_inclusive_symlink_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let real_root = dir.path().join("real-root");
        std::fs::create_dir_all(real_root.join("sub")).unwrap();
        std::fs::write(real_root.join("sub/file.txt"), b"ok").unwrap();
        let canonical_root = real_root.canonicalize().unwrap();

        // Normal existing and absent paths succeed under real root.
        assert_eq!(
            confined(&real_root, Path::new("sub/file.txt")).unwrap(),
            canonical_root.join("sub/file.txt")
        );
        assert_eq!(
            confined(&real_root, Path::new("sub/new/child.txt")).unwrap(),
            canonical_root.join("sub/new/child.txt")
        );

        // Resolved symlinked root (e.g. symlinked INSTRUKT_HOME or state/) is accepted.
        let linked_root = dir.path().join("linked-root");
        std::os::unix::fs::symlink(&real_root, &linked_root).unwrap();
        assert_eq!(
            confined(&linked_root, Path::new("sub/file.txt")).unwrap(),
            canonical_root.join("sub/file.txt")
        );

        // Dangling symlink root is refused.
        let dangling_root = dir.path().join("dangling-root");
        std::os::unix::fs::symlink(outside.path().join("missing"), &dangling_root).unwrap();
        assert!(matches!(
            confined(&dangling_root, Path::new("file.txt")),
            Err(FsError::Unconfined { .. })
        ));

        // Non-normal components (`..`, absolute) are refused.
        assert!(matches!(
            confined(&real_root, Path::new("../escape")),
            Err(FsError::Unconfined { .. })
        ));
        assert!(matches!(
            confined(&real_root, Path::new("/etc/passwd")),
            Err(FsError::Unconfined { .. })
        ));

        // Intermediate symlink is refused.
        std::os::unix::fs::symlink(outside.path(), real_root.join("escape-dir")).unwrap();
        assert!(matches!(
            confined(&real_root, Path::new("escape-dir/file.txt")),
            Err(FsError::Unconfined { .. })
        ));

        // Leaf symlink is refused.
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, b"secret").unwrap();
        std::os::unix::fs::symlink(&target, real_root.join("sub/leaf-link")).unwrap();
        assert!(matches!(
            confined(&real_root, Path::new("sub/leaf-link")),
            Err(FsError::Unconfined { .. })
        ));
    }

    #[test]
    fn dir_writable_walks_to_nearest_existing_ancestor_without_creating_dirs() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a/b/c");
        assert!(dir_writable(&nested));
        assert!(!dir.path().join("a").exists());

        let readonly = dir.path().join("ro");
        std::fs::create_dir(&readonly).unwrap();
        std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o500)).unwrap();
        let blocked = readonly.join("missing/child");
        let writable_under_ro = dir_writable(&blocked);
        std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!writable_under_ro);
        assert!(!readonly.join("missing").exists());

        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        assert!(!dir_writable(&file.join("child")));
    }

    #[test]
    fn walk_error_helpers_preserve_failing_path_and_os_cause() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();

        // Nonexistent root: verifies OS cause and ErrorKind preservation under any UID.
        let missing = dir.path().join("does-not-exist");
        let missing_err = walkdir::WalkDir::new(&missing)
            .into_iter()
            .next()
            .unwrap()
            .unwrap_err();
        let expected_os = missing_err.io_error().unwrap().to_string();
        let message = walk_error_message(&missing_err);
        assert!(
            message.contains(&missing.display().to_string()) && message.contains(&expected_os),
            "walk_error_message dropped path or OS cause: `{message}`"
        );
        let io = walk_error_into_io(missing_err);
        assert_eq!(io.kind(), io::ErrorKind::NotFound);
        assert!(
            io.to_string().contains(&missing.display().to_string())
                && io.to_string().contains(&expected_os),
            "walk_error_into_io dropped path or OS cause: `{io}`"
        );

        // Nested child failure below the walk root: verifies the failing child
        // path and OS cause survive conversion even when a caller only holds
        // the converted io::Error.
        let nested_parent = dir.path().join("nested");
        let locked = nested_parent.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let nested_err = walkdir::WalkDir::new(&nested_parent)
            .into_iter()
            .find_map(Result::err);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        if let Some(err) = nested_err {
            let child_os = err.io_error().unwrap().to_string();
            let child_path = locked.display().to_string();
            let child_msg = walk_error_message(&err);
            assert!(
                child_msg.contains(&child_path) && child_msg.contains(&child_os),
                "nested walk_error_message dropped child path or OS cause: `{child_msg}`"
            );
            let child_io = walk_error_into_io(err);
            assert_eq!(child_io.kind(), io::ErrorKind::PermissionDenied);
            assert!(
                child_io.to_string().contains(&child_path)
                    && child_io.to_string().contains(&child_os),
                "nested walk_error_into_io dropped child path or OS cause: `{child_io}`"
            );
        }

        // Symlink loop below the walk root: works under any UID and preserves the child path.
        let loop_root = dir.path().join("loop-root");
        std::fs::create_dir(&loop_root).unwrap();
        let loop_link = loop_root.join("back");
        std::os::unix::fs::symlink(&loop_root, &loop_link).unwrap();
        let loop_err = walkdir::WalkDir::new(&loop_root)
            .follow_links(true)
            .into_iter()
            .find_map(Result::err)
            .unwrap();
        let loop_io = walk_error_into_io(loop_err);
        assert_eq!(loop_io.kind(), io::ErrorKind::Other);
        assert!(
            loop_io
                .to_string()
                .contains(&loop_link.display().to_string()),
            "loop walk_error_into_io dropped child path: `{loop_io}`"
        );
    }
}
