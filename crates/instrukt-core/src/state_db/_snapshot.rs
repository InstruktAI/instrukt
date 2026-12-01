//! Sidecar-free SQLite inspection, within the subset of SQLite's file format
//! `project/instrukt/spec/feature/work/state-database` declares: a database
//! file that is empty or starts with a valid header, a write-ahead log that is
//! empty or framed and checksummed, a rollback journal that is absent or all
//! zero; everything else is refused with the retry door. A store's version
//! is read from the header and the log's frames, one frame at a time; an
//! image of the store is reconstructed in memory through the last committed
//! frame and opened by SQLite itself. Both are read inside one stability,
//! journal and lock-probe loop. Only a process that has not opened the store
//! through SQLite reads its files: in one that has, closing their descriptors
//! would release the locks its connections hold, so the store is read
//! through SQLite there ([`crate::fsx::outside_sqlite`]).
//! WAL framing/checksums: https://www.sqlite.org/fileformat2.html#walformat
use super::{Connection, StoreError};
use backon::{BlockingRetryable, BlockingSleeper, ExponentialBuilder};
use rustix::io::Errno;
use rustix::process::{Flock, FlockOffsetType, FlockType, fcntl_getlk};
use std::cell::RefCell;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// SQLite's POSIX byte-range lock window on the database file
/// (`PENDING_BYTE = 0x4000_0000`, `RESERVED_BYTE = 0x4000_0001`,
/// `SHARED_FIRST = 0x4000_0002`, `SHARED_SIZE = 510`).
/// Active rollback-journal writers hold `F_WRLCK` on `RESERVED` (upgrading to
/// `PENDING` + `EXCLUSIVE`), and active hot-journal recovery holds `F_WRLCK`
/// on `PENDING` + `EXCLUSIVE`.
const SQLITE_LOCK_START: u64 = 0x4000_0000;
const SQLITE_LOCK_LEN: u64 = 512;

/// SQLite's WAL-index write/checkpoint/recovery lock bytes in `-shm`
/// (`UNIX_SHM_BASE = 120`: `WAL_WRITE_LOCK`, `WAL_CKPT_LOCK`, `WAL_RECOVER_LOCK`).
const SQLITE_SHM_WRITE_LOCK_START: u64 = 120;
const SQLITE_SHM_WRITE_LOCK_LEN: u64 = 3;

const ROLLBACK_PENDING_MESSAGE: &str =
    "rollback recovery is pending; inspect after the writing operation completes";
const STATE_CHANGED_MESSAGE: &str = "state changed during inspection; retry the read";
const INVALID_SNAPSHOT_MESSAGE: &str =
    "invalid SQLite/WAL snapshot; retry after the writer completes recovery";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SnapshotFile {
    Main,
    Wal,
    Journal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockTarget {
    Main,
    Shm,
}

#[derive(Debug, PartialEq, Eq)]
enum SnapshotImage {
    Empty,
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockProbe {
    /// Another process holds `F_WRLCK` in the probed byte range.
    ActiveWriter,
    /// No conflicting `F_WRLCK` is held (`F_UNLCK`).
    Unlocked,
    /// The probed file did not exist.
    Missing,
}

enum AttemptError {
    Retryable(StoreError),
    Terminal(StoreError),
}

impl AttemptError {
    fn is_retryable(&self) -> bool {
        matches!(self, Self::Retryable(_))
    }

    fn into_inner(self) -> StoreError {
        match self {
            Self::Retryable(err) | Self::Terminal(err) => err,
        }
    }
}

fn snapshot_backoff() -> ExponentialBuilder {
    ExponentialBuilder::default()
        .with_min_delay(Duration::from_millis(2))
        .with_max_delay(Duration::from_millis(50))
        .without_max_times()
        .with_total_delay(Some(super::BUSY_TIMEOUT))
}

pub(super) fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}
fn bytes(store: &'static str, path: &Path) -> Result<Vec<u8>, StoreError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(StoreError::invalid(store, path, e.to_string())),
    }
}
fn has_nonzero(bytes: &[u8]) -> bool {
    bytes.iter().any(|b| *b != 0)
}
/// Probes POSIX `fcntl(F_GETLK)` with `F_RDLCK` on an `O_RDONLY` descriptor so
/// only conflicting `F_WRLCK` holds report `ActiveWriter`, shared readers are
/// ignored, no lock is taken, and no file is created. Safe to close because
/// callers run inside [`crate::fsx::outside_sqlite`].
fn probe_write_lock(
    store: &'static str,
    path: &Path,
    start: u64,
    length: u64,
) -> Result<LockProbe, StoreError> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(LockProbe::Missing),
        Err(e) => return Err(StoreError::invalid(store, path, e.to_string())),
    };
    let probe = Flock {
        start,
        length,
        pid: None,
        typ: FlockType::ReadLock,
        offset_type: FlockOffsetType::Set,
    };
    loop {
        match fcntl_getlk(&file, &probe) {
            Ok(Some(_)) => return Ok(LockProbe::ActiveWriter),
            Ok(None) => return Ok(LockProbe::Unlocked),
            Err(Errno::INTR) => continue,
            Err(err) => {
                return Err(StoreError::invalid(
                    store,
                    path,
                    std::io::Error::from(err).to_string(),
                ));
            }
        }
    }
}
fn open_memory_connection(store: &'static str, path: &Path) -> Result<Connection, StoreError> {
    let sql = StoreError::sqlite(store, path);
    let conn = Connection::open_in_memory().map_err(&sql)?;
    conn.pragma_update(None, "temp_store", "MEMORY")
        .map_err(&sql)?;
    Ok(conn)
}
/// One observation of a store's files.
trait Observation {
    /// The rollback journal's bytes.
    fn journal(&self) -> &[u8];
    /// Whether no file holds anything: a store not created yet.
    fn is_empty(&self) -> bool;
}

/// The whole files, for an image of the store.
struct Files {
    main: Vec<u8>,
    wal: Vec<u8>,
    journal: Vec<u8>,
}

impl Observation for Files {
    fn journal(&self) -> &[u8] {
        &self.journal
    }
    fn is_empty(&self) -> bool {
        self.main.is_empty() && self.wal.is_empty() && self.journal.is_empty()
    }
}

/// Observes the store's files until a re-check (`still`) finds them as
/// observed, waits out a
/// rollback journal while its writer holds the database's lock, refuses an
/// orphaned one, and hands the settled observation to `finish`; a failure
/// there is retried while a writer holds a lock, or once otherwise. `None`
/// is a store not created yet. The first pair names the store and its
/// file; the second is the backoff and the sleeper it waits with.
fn acquire<O: Observation, T>(
    (store, path): (&'static str, &Path),
    (backoff, sleeper): (ExponentialBuilder, impl BlockingSleeper),
    mut observe: impl FnMut() -> Result<O, StoreError>,
    mut still: impl FnMut(&O) -> Result<bool, StoreError>,
    mut read_journal: impl FnMut() -> Result<Vec<u8>, StoreError>,
    mut probe_lock: impl FnMut(LockTarget) -> Result<LockProbe, StoreError>,
    mut finish: impl FnMut(O) -> Result<T, StoreError>,
) -> Result<Option<T>, StoreError> {
    let mut invalid_retries: u8 = 0;
    let attempt = || -> Result<Option<T>, AttemptError> {
        let mut ticket_3883_retried = false;
        loop {
            let first = observe().map_err(AttemptError::Terminal)?;
            if !still(&first).map_err(AttemptError::Terminal)? {
                invalid_retries = 0;
                return Err(AttemptError::Retryable(StoreError::invalid(
                    store,
                    path,
                    STATE_CHANGED_MESSAGE,
                )));
            }
            if has_nonzero(first.journal()) {
                invalid_retries = 0;
                match probe_lock(LockTarget::Main).map_err(AttemptError::Terminal)? {
                    LockProbe::ActiveWriter | LockProbe::Missing => {
                        return Err(AttemptError::Retryable(StoreError::invalid(
                            store,
                            path,
                            ROLLBACK_PENDING_MESSAGE,
                        )));
                    }
                    LockProbe::Unlocked => {
                        // SQLite Ticket #3883: a writer may unlink or zero `-journal`
                        // and release its lock between our read and `F_GETLK`, or a
                        // new writer may start a fresh journal. Re-check `-journal`
                        // before concluding an orphaned hot journal.
                        let recheck = read_journal().map_err(AttemptError::Terminal)?;
                        if !has_nonzero(&recheck) || recheck != first.journal() {
                            if !ticket_3883_retried {
                                ticket_3883_retried = true;
                                continue;
                            }
                            return Err(AttemptError::Retryable(StoreError::invalid(
                                store,
                                path,
                                STATE_CHANGED_MESSAGE,
                            )));
                        }
                        return Err(AttemptError::Terminal(StoreError::invalid(
                            store,
                            path,
                            ROLLBACK_PENDING_MESSAGE,
                        )));
                    }
                }
            }
            if first.is_empty() {
                return Ok(None);
            }
            match finish(first) {
                Ok(value) => return Ok(Some(value)),
                Err(err) => {
                    let main_active = matches!(
                        probe_lock(LockTarget::Main).map_err(AttemptError::Terminal)?,
                        LockProbe::ActiveWriter | LockProbe::Missing
                    );
                    let wal_active = !main_active
                        && matches!(
                            probe_lock(LockTarget::Shm).map_err(AttemptError::Terminal)?,
                            LockProbe::ActiveWriter
                        );
                    if main_active || wal_active {
                        invalid_retries = 0;
                        return Err(AttemptError::Retryable(err));
                    }
                    if invalid_retries == 0 {
                        invalid_retries = 1;
                        return Err(AttemptError::Retryable(err));
                    }
                    return Err(AttemptError::Terminal(err));
                }
            }
        }
    };

    attempt
        .retry(backoff)
        .when(AttemptError::is_retryable)
        .sleep(sleeper)
        .call()
        .map_err(AttemptError::into_inner)
}

/// A stable image of the store, read through `read_file`.
fn acquire_image(
    store: &'static str,
    path: &Path,
    backoff: ExponentialBuilder,
    sleeper: impl BlockingSleeper,
    read_file: impl FnMut(SnapshotFile) -> Result<Vec<u8>, StoreError>,
    probe_lock: impl FnMut(LockTarget) -> Result<LockProbe, StoreError>,
) -> Result<SnapshotImage, StoreError> {
    let read_file = RefCell::new(read_file);
    let read = |file| (read_file.borrow_mut())(file);
    let image = acquire(
        (store, path),
        (backoff, sleeper),
        || {
            Ok(Files {
                main: read(SnapshotFile::Main)?,
                wal: read(SnapshotFile::Wal)?,
                journal: read(SnapshotFile::Journal)?,
            })
        },
        // Re-read in the same order, stopping at the first file that changed.
        |files| {
            Ok(read(SnapshotFile::Main)? == files.main
                && read(SnapshotFile::Wal)? == files.wal
                && read(SnapshotFile::Journal)? == files.journal)
        },
        || read(SnapshotFile::Journal),
        probe_lock,
        |files| fold(store, path, files.main, &files.wal),
    )?;
    Ok(image.map_or(SnapshotImage::Empty, SnapshotImage::Bytes))
}

/// What the files hold of a store's version: page 1's header from the
/// database file, the version in the log's last committed image of page 1
/// (`Err` for a log outside the subset), the log's length and the journal.
#[derive(PartialEq)]
struct VersionFiles {
    header: Vec<u8>,
    wal_length: u64,
    logged: Result<Option<u32>, ()>,
    journal: Vec<u8>,
}

impl Observation for VersionFiles {
    fn journal(&self) -> &[u8] {
        &self.journal
    }
    fn is_empty(&self) -> bool {
        self.header.is_empty() && self.wal_length == 0 && self.journal.is_empty()
    }
}

/// The schema version of the store at `path`; `None` when this process has
/// opened it through SQLite and reads it live instead. Neither file is held
/// in memory: the header, then the log one frame at a time.
pub(super) fn user_version(store: &'static str, path: &Path) -> Result<Option<u32>, StoreError> {
    crate::fsx::outside_sqlite(path, || read_version(store, path)).transpose()
}

fn read_version(store: &'static str, path: &Path) -> Result<u32, StoreError> {
    let wal_path = sidecar(path, "-wal");
    let shm_path = sidecar(path, "-shm");
    let journal = sidecar(path, "-journal");
    let version = acquire(
        (store, path),
        (snapshot_backoff(), std::thread::sleep),
        || observe_version(store, path, &wal_path, &journal),
        |files| Ok(observe_version(store, path, &wal_path, &journal)? == *files),
        || bytes(store, &journal),
        |target| probe(store, path, &shm_path, target),
        |files| settled_version(store, path, &files),
    )?;
    Ok(version.unwrap_or(0))
}

fn observe_version(
    store: &'static str,
    path: &Path,
    wal_path: &Path,
    journal: &Path,
) -> Result<VersionFiles, StoreError> {
    let failed =
        |at: &Path, error: std::io::Error| StoreError::invalid(store, at, error.to_string());
    let mut header = Vec::new();
    match std::fs::File::open(path) {
        Ok(file) => {
            file.take(100)
                .read_to_end(&mut header)
                .map_err(|error| failed(path, error))?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed(path, error)),
    }
    let (wal_length, logged) = match std::fs::File::open(wal_path) {
        Ok(file) => {
            let length = file
                .metadata()
                .map_err(|error| failed(wal_path, error))?
                .len();
            let logged = match logged_version(std::io::BufReader::new(file)) {
                Ok(version) => Ok(version),
                Err(WalkError::Invalid) => Err(()),
                Err(WalkError::Io(error)) => return Err(failed(wal_path, error)),
            };
            (length, logged)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (0, Ok(None)),
        Err(error) => return Err(failed(wal_path, error)),
    };
    Ok(VersionFiles {
        header,
        wal_length,
        logged,
        journal: bytes(store, journal)?,
    })
}

/// The version in the log's last committed image of page 1, if any.
fn logged_version(wal: impl std::io::Read) -> Result<Option<u32>, WalkError> {
    let (mut pending, mut committed) = (None, None);
    walk_wal(wal, |frame| {
        if frame.page == 1 {
            pending = Some(be(&frame.data[USER_VERSION..]));
        }
        if frame.commit != 0
            && let Some(version) = pending.take()
        {
            committed = Some(version);
        }
        Ok(())
    })?;
    Ok(committed)
}

/// Offset of `user_version` in page 1, which begins with the database header.
const USER_VERSION: usize = 60;

fn settled_version(
    store: &'static str,
    path: &Path,
    files: &VersionFiles,
) -> Result<u32, StoreError> {
    let invalid = || StoreError::invalid(store, path, INVALID_SNAPSHOT_MESSAGE);
    let logged = files.logged.map_err(|()| invalid())?;
    if files.header.len() < 100 || &files.header[..16] != b"SQLite format 3\0" {
        return Err(invalid());
    }
    Ok(logged.unwrap_or_else(|| be(&files.header[USER_VERSION..])))
}

fn probe(
    store: &'static str,
    path: &Path,
    shm_path: &Path,
    target: LockTarget,
) -> Result<LockProbe, StoreError> {
    match target {
        LockTarget::Main => probe_write_lock(store, path, SQLITE_LOCK_START, SQLITE_LOCK_LEN),
        LockTarget::Shm => probe_write_lock(
            store,
            shm_path,
            SQLITE_SHM_WRITE_LOCK_START,
            SQLITE_SHM_WRITE_LOCK_LEN,
        ),
    }
}

/// One frame of a write-ahead log that [`walk_wal`] counted.
struct Frame<'a> {
    page: u32,
    /// The database's size in pages after this commit frame; `0` for a
    /// frame that commits nothing.
    commit: u32,
    data: &'a [u8],
}

/// Why a walk of a write-ahead log stopped short.
enum WalkError {
    /// The log is outside the declared subset.
    Invalid,
    /// Reading it failed otherwise than by its end.
    Io(std::io::Error),
}

/// How much of a buffer one read filled.
enum Filled {
    Nothing,
    Part,
    All,
}

fn fill(reader: &mut impl std::io::Read, buffer: &mut [u8]) -> Result<Filled, WalkError> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => {
                return Ok(if filled == 0 {
                    Filled::Nothing
                } else {
                    Filled::Part
                });
            }
            Ok(read) => filled += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(WalkError::Io(error)),
        }
    }
    Ok(Filled::All)
}

/// Walks the write-ahead log read from `wal` with one frame buffer: an empty
/// log has no frames; otherwise its header must carry a known magic, format
/// version `3007000`, a power-of-two page size from 512 to 65536 and a valid
/// checksum. Frames then count in order while their salts match the header's
/// and their checksums chain; the first that does not, or the end of the log,
/// ends the walk. Any other read error is returned.
fn walk_wal(
    mut wal: impl std::io::Read,
    mut each: impl FnMut(Frame<'_>) -> Result<(), WalkError>,
) -> Result<(), WalkError> {
    let mut header = [0u8; 32];
    match fill(&mut wal, &mut header)? {
        Filled::Nothing => return Ok(()),
        Filled::Part => return Err(WalkError::Invalid),
        Filled::All => {}
    }
    let magic = be(&header);
    if !matches!(magic, 0x377f0682 | 0x377f0683) || be(&header[4..]) != 3_007_000 {
        return Err(WalkError::Invalid);
    }
    let big = magic & 1 != 0;
    let size = be(&header[8..]) as usize;
    if !(512..=65536).contains(&size) || !size.is_power_of_two() {
        return Err(WalkError::Invalid);
    }
    let mut sum = checksum(&header[..24], big, (0, 0));
    if sum != (be(&header[24..]), be(&header[28..])) {
        return Err(WalkError::Invalid);
    }
    let mut frame = vec![0u8; size + 24];
    loop {
        match fill(&mut wal, &mut frame)? {
            Filled::Nothing | Filled::Part => return Ok(()),
            Filled::All => {}
        }
        if frame[8..16] != header[16..24] || be(&frame) == 0 {
            return Ok(());
        }
        let next = checksum(&frame[24..], big, checksum(&frame[..8], big, sum));
        if next != (be(&frame[16..]), be(&frame[20..])) {
            return Ok(());
        }
        sum = next;
        each(Frame {
            page: be(&frame),
            commit: be(&frame[4..]),
            data: &frame[24..],
        })?;
    }
}

/// The store at `path` as an in-memory image; `None` when this process has
/// opened it through SQLite and reads it live instead.
pub(super) fn read(store: &'static str, path: &Path) -> Result<Option<Connection>, StoreError> {
    crate::fsx::outside_sqlite(path, || copy(store, path)).transpose()
}
fn copy(store: &'static str, path: &Path) -> Result<Connection, StoreError> {
    let wal_path = sidecar(path, "-wal");
    let shm_path = sidecar(path, "-shm");
    let journal = sidecar(path, "-journal");
    let image = acquire_image(
        store,
        path,
        snapshot_backoff(),
        std::thread::sleep,
        |file| match file {
            SnapshotFile::Main => bytes(store, path),
            SnapshotFile::Wal => bytes(store, &wal_path),
            SnapshotFile::Journal => bytes(store, &journal),
        },
        |target| probe(store, path, &shm_path, target),
    )?;
    let mut conn = open_memory_connection(store, path)?;
    if let SnapshotImage::Bytes(image) = image {
        conn.deserialize_read_exact(
            super::rusqlite::MAIN_DB,
            image.as_slice(),
            image.len(),
            false,
        )
        .map_err(StoreError::sqlite(store, path))?;
    }
    Ok(conn)
}
fn be(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}
fn checksum(bytes: &[u8], big: bool, mut sum: (u32, u32)) -> (u32, u32) {
    for words in bytes.as_chunks::<8>().0 {
        let word = |part: &[u8]| {
            if big {
                be(part)
            } else {
                u32::from_le_bytes([part[0], part[1], part[2], part[3]])
            }
        };
        sum.0 = sum.0.wrapping_add(word(&words[..4])).wrapping_add(sum.1);
        sum.1 = sum.1.wrapping_add(word(&words[4..])).wrapping_add(sum.0);
    }
    sum
}
fn fold(
    store: &'static str,
    path: &Path,
    mut main: Vec<u8>,
    wal: &[u8],
) -> Result<Vec<u8>, StoreError> {
    let invalid = || StoreError::invalid(store, path, INVALID_SNAPSHOT_MESSAGE);
    if main.len() < 100 || &main[..16] != b"SQLite format 3\0" {
        return Err(invalid());
    }
    let mut pending: Vec<(usize, Vec<u8>)> = Vec::new();
    let walked = walk_wal(wal, |frame| {
        pending.push((frame.page as usize, frame.data.to_vec()));
        let pages = frame.commit as usize;
        if pages != 0 {
            let size = frame.data.len();
            let length = pages.checked_mul(size).ok_or(WalkError::Invalid)?;
            if length > main.len().saturating_add(wal.len()) {
                return Err(WalkError::Invalid);
            }
            main.resize(length, 0);
            for (pg, data) in pending.drain(..) {
                if pg <= pages {
                    let offset = (pg - 1).checked_mul(size).ok_or(WalkError::Invalid)?;
                    main[offset..offset + size].copy_from_slice(&data);
                }
            }
        }
        Ok(())
    });
    if walked.is_err() {
        return Err(invalid());
    }
    if main.len() < 100 {
        return Err(invalid());
    }
    // The WAL has already been applied; the deserialized image has no disk journal.
    main[18] = 1;
    main[19] = 1;
    Ok(main)
}

#[cfg(test)]
mod tests {
    use super::{
        INVALID_SNAPSHOT_MESSAGE, LockProbe, LockTarget, ROLLBACK_PENDING_MESSAGE, SnapshotFile,
        SnapshotImage, acquire_image, snapshot_backoff,
    };
    use crate::fsx::FsError;
    use crate::state_db::StoreError;
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn sqlite_header(journal_version: u8, marker: u8) -> Vec<u8> {
        let mut bytes = vec![0u8; 100];
        bytes[..16].copy_from_slice(b"SQLite format 3\0");
        bytes[18] = journal_version;
        bytes[19] = journal_version;
        bytes[60] = marker;
        bytes
    }

    fn wal_header(marker: u8) -> Vec<u8> {
        sqlite_header(2, marker)
    }

    fn folded_header(marker: u8) -> Vec<u8> {
        sqlite_header(1, marker)
    }

    fn nonzero_journal() -> Vec<u8> {
        let mut bytes = vec![0u8; 512];
        bytes[..8].copy_from_slice(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]);
        bytes
    }

    fn run_script(
        mut reads: VecDeque<(SnapshotFile, Result<Vec<u8>, StoreError>)>,
        mut probes: VecDeque<(LockTarget, Result<LockProbe, StoreError>)>,
    ) -> (Result<SnapshotImage, StoreError>, Vec<Duration>) {
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&sleeps);
        let result = acquire_image(
            "test store",
            Path::new("test.db"),
            snapshot_backoff(),
            move |delay| recorded.lock().unwrap().push(delay),
            |file| {
                let (expected, outcome) = reads
                    .pop_front()
                    .unwrap_or_else(|| panic!("unexpected read of {file:?}"));
                assert_eq!(file, expected);
                outcome
            },
            |target| {
                let (expected, outcome) = probes
                    .pop_front()
                    .unwrap_or_else(|| panic!("unexpected lock probe of {target:?}"));
                assert_eq!(target, expected);
                outcome
            },
        );
        assert!(reads.is_empty(), "unconsumed reads: {}", reads.len());
        assert!(probes.is_empty(), "unconsumed probes: {}", probes.len());
        let delays = sleeps.lock().unwrap().clone();
        (result, delays)
    }

    fn push_stable_reads(
        reads: &mut VecDeque<(SnapshotFile, Result<Vec<u8>, StoreError>)>,
        main: &[u8],
        wal: &[u8],
        journal: &[u8],
    ) {
        for _ in 0..2 {
            reads.push_back((SnapshotFile::Main, Ok(main.to_vec())));
            reads.push_back((SnapshotFile::Wal, Ok(wal.to_vec())));
            reads.push_back((SnapshotFile::Journal, Ok(journal.to_vec())));
        }
    }

    #[test]
    fn active_rollback_writer_retries_with_backoff_until_committed_image_appears() {
        let mut reads = VecDeque::new();
        push_stable_reads(&mut reads, &wal_header(1), &[], &nonzero_journal());
        push_stable_reads(&mut reads, &wal_header(2), &[], &[]);
        let probes = VecDeque::from([(LockTarget::Main, Ok(LockProbe::ActiveWriter))]);

        let (result, sleeps) = run_script(reads, probes);
        assert_eq!(result.unwrap(), SnapshotImage::Bytes(folded_header(2)));
        assert_eq!(sleeps, vec![Duration::from_millis(2)]);
    }

    #[test]
    fn ticket_3883_vanished_journal_retries_immediately_without_sleeping() {
        let mut reads = VecDeque::new();
        push_stable_reads(&mut reads, &wal_header(1), &[], &nonzero_journal());
        // Ticket #3883 re-check sees the journal gone after F_GETLK returned F_UNLCK.
        reads.push_back((SnapshotFile::Journal, Ok(vec![])));
        push_stable_reads(&mut reads, &wal_header(2), &[], &[]);
        let probes = VecDeque::from([(LockTarget::Main, Ok(LockProbe::Unlocked))]);

        let (result, sleeps) = run_script(reads, probes);
        assert_eq!(result.unwrap(), SnapshotImage::Bytes(folded_header(2)));
        assert!(sleeps.is_empty());
    }

    #[test]
    fn orphaned_hot_journal_fails_immediately_without_retrying() {
        let journal = nonzero_journal();
        let mut reads = VecDeque::new();
        push_stable_reads(&mut reads, &wal_header(1), &[], &journal);
        reads.push_back((SnapshotFile::Journal, Ok(journal)));
        let probes = VecDeque::from([(LockTarget::Main, Ok(LockProbe::Unlocked))]);

        let (result, sleeps) = run_script(reads, probes);
        match result {
            Err(StoreError::Invalid { message, .. }) => {
                assert_eq!(message, ROLLBACK_PENDING_MESSAGE)
            }
            other => panic!("expected StoreError::Invalid, got {other:?}"),
        }
        assert!(sleeps.is_empty());
    }

    #[test]
    fn lock_probe_error_propagates_without_falling_back_to_unlocked() {
        let mut reads = VecDeque::new();
        push_stable_reads(&mut reads, &wal_header(1), &[], &nonzero_journal());
        let probes = VecDeque::from([(
            LockTarget::Main,
            Err(StoreError::Lock(FsError::NoParent {
                path: PathBuf::from("test.db"),
            })),
        )]);

        let (result, sleeps) = run_script(reads, probes);
        assert!(matches!(
            result,
            Err(StoreError::Lock(FsError::NoParent { .. }))
        ));
        assert!(sleeps.is_empty());
    }

    #[test]
    fn zero_byte_image_with_no_sidecars_returns_empty_snapshot() {
        let mut reads = VecDeque::new();
        push_stable_reads(&mut reads, &[], &[], &[]);

        let (result, sleeps) = run_script(reads, VecDeque::new());
        assert_eq!(result.unwrap(), SnapshotImage::Empty);
        assert!(sleeps.is_empty());
    }

    #[test]
    fn corrupt_non_empty_image_with_no_active_writer_fails_after_one_confirmation_retry() {
        let corrupt = b"not a sqlite database";
        let mut reads = VecDeque::new();
        push_stable_reads(&mut reads, corrupt, &[], &[]);
        push_stable_reads(&mut reads, corrupt, &[], &[]);
        let probes = VecDeque::from([
            (LockTarget::Main, Ok(LockProbe::Unlocked)),
            (LockTarget::Shm, Ok(LockProbe::Missing)),
            (LockTarget::Main, Ok(LockProbe::Unlocked)),
            (LockTarget::Shm, Ok(LockProbe::Missing)),
        ]);

        let (result, sleeps) = run_script(reads, probes);
        match result {
            Err(StoreError::Invalid { message, .. }) => {
                assert_eq!(message, INVALID_SNAPSHOT_MESSAGE)
            }
            other => panic!("expected StoreError::Invalid, got {other:?}"),
        }
        assert_eq!(sleeps, vec![Duration::from_millis(2)]);
    }

    #[test]
    fn concurrent_file_change_retries_through_exponential_backoff_until_stable() {
        let mut reads = VecDeque::new();
        // Attempt 1: main mutates between first and second read.
        reads.push_back((SnapshotFile::Main, Ok(wal_header(1))));
        reads.push_back((SnapshotFile::Wal, Ok(vec![])));
        reads.push_back((SnapshotFile::Journal, Ok(vec![])));
        reads.push_back((SnapshotFile::Main, Ok(wal_header(2))));
        // Attempt 2: main mutates again.
        reads.push_back((SnapshotFile::Main, Ok(wal_header(2))));
        reads.push_back((SnapshotFile::Wal, Ok(vec![])));
        reads.push_back((SnapshotFile::Journal, Ok(vec![])));
        reads.push_back((SnapshotFile::Main, Ok(wal_header(3))));
        // Attempt 3: stable.
        push_stable_reads(&mut reads, &wal_header(3), &[], &[]);

        let (result, sleeps) = run_script(reads, VecDeque::new());
        assert_eq!(result.unwrap(), SnapshotImage::Bytes(folded_header(3)));
        assert_eq!(
            sleeps,
            vec![Duration::from_millis(2), Duration::from_millis(4)]
        );
    }

    mod version {
        use super::super::{WalkError, checksum, logged_version, read_version, sidecar};
        use crate::state_db::StoreError;
        use std::path::Path;

        const PAGE: usize = 512;

        /// A database file whose page 1 records `version`.
        fn database(version: u32) -> Vec<u8> {
            let mut page = vec![0u8; PAGE];
            page[..16].copy_from_slice(b"SQLite format 3\0");
            page[60..64].copy_from_slice(&version.to_be_bytes());
            page
        }

        /// A big-endian write-ahead log of `frames`: (page, commit size,
        /// page data), its checksums chained.
        fn wal(format: u32, frames: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend(0x377f_0683_u32.to_be_bytes());
            out.extend(format.to_be_bytes());
            out.extend((PAGE as u32).to_be_bytes());
            out.extend(0_u32.to_be_bytes());
            out.extend([1, 2, 3, 4, 5, 6, 7, 8]);
            let mut sum = checksum(&out[..24], true, (0, 0));
            out.extend(sum.0.to_be_bytes());
            out.extend(sum.1.to_be_bytes());
            for (page, commit, data) in frames {
                let mut header = Vec::new();
                header.extend(page.to_be_bytes());
                header.extend(commit.to_be_bytes());
                sum = checksum(data, true, checksum(&header, true, sum));
                out.extend(&header);
                out.extend([1, 2, 3, 4, 5, 6, 7, 8]);
                out.extend(sum.0.to_be_bytes());
                out.extend(sum.1.to_be_bytes());
                out.extend(data);
            }
            out
        }

        fn store(dir: &Path, main: &[u8], log: Option<&[u8]>) -> std::path::PathBuf {
            let path = dir.join("store.db");
            std::fs::write(&path, main).unwrap();
            if let Some(log) = log {
                std::fs::write(sidecar(&path, "-wal"), log).unwrap();
            }
            path
        }

        fn version_of(main: &[u8], log: Option<&[u8]>) -> Result<u32, StoreError> {
            let dir = tempfile::tempdir().unwrap();
            read_version("store", &store(dir.path(), main, log))
        }

        #[test]
        fn a_version_committed_only_to_the_log_is_read_from_it() {
            let log = wal(3_007_000, &[(1, 1, database(7))]);
            assert_eq!(version_of(&database(3), Some(&log)).unwrap(), 7);
        }

        #[test]
        fn an_uncommitted_frame_spilled_to_the_log_leaves_the_header_version() {
            let log = wal(3_007_000, &[(1, 0, database(7))]);
            assert_eq!(version_of(&database(3), Some(&log)).unwrap(), 3);
        }

        #[test]
        fn after_a_rolled_back_frame_the_next_commit_carries_the_version() {
            let log = wal(
                3_007_000,
                &[
                    (1, 0, database(5)),
                    (1, 1, database(7)),
                    (1, 0, database(9)),
                ],
            );
            assert_eq!(version_of(&database(3), Some(&log)).unwrap(), 7);
        }

        #[test]
        fn a_database_without_the_sqlite_magic_is_refused() {
            let mut main = database(3);
            main[..16].copy_from_slice(b"not a database!!");
            assert!(matches!(
                version_of(&main, None),
                Err(StoreError::Invalid { .. })
            ));
        }

        #[test]
        fn a_log_of_an_unknown_format_version_is_refused() {
            let log = wal(3_007_001, &[(1, 1, database(7))]);
            assert!(matches!(
                version_of(&database(3), Some(&log)),
                Err(StoreError::Invalid { .. })
            ));
        }

        #[test]
        fn a_log_header_with_a_bad_checksum_is_refused() {
            let mut log = wal(3_007_000, &[(1, 1, database(7))]);
            log[31] ^= 0xff;
            assert!(matches!(
                version_of(&database(3), Some(&log)),
                Err(StoreError::Invalid { .. })
            ));
        }

        /// A log that fails with `kind` after its header.
        struct Failing {
            header: std::io::Cursor<Vec<u8>>,
            kind: std::io::ErrorKind,
        }

        impl std::io::Read for Failing {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                match self.header.read(buf)? {
                    0 => Err(std::io::Error::from(self.kind)),
                    read => Ok(read),
                }
            }
        }

        #[test]
        fn a_read_error_other_than_the_end_of_the_log_is_propagated() {
            let header = wal(3_007_000, &[])[..32].to_vec();
            let failing = Failing {
                header: std::io::Cursor::new(header),
                kind: std::io::ErrorKind::PermissionDenied,
            };
            assert!(matches!(logged_version(failing), Err(WalkError::Io(_))));
        }
    }
}
