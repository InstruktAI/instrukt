//! Sidecar-free SQLite inspection. A stable main/WAL image is reconstructed in
//! memory through the last checksum-valid commit, then opened by SQLite itself.
//! Only a process that has not opened the store through SQLite copies it: in
//! one that has, closing the copy's descriptors would release the locks its
//! connections hold, so the store is read through SQLite there
//! ([`crate::fsx::outside_sqlite`]).
//! A store's schema version alone is read the same way without an image:
//! from the database header and the log's frames for page 1, streamed.
//! WAL framing/checksums: https://www.sqlite.org/fileformat2.html#walformat
use super::{Connection, StoreError};
use std::io::Read as _;
use std::path::{Path, PathBuf};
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
/// The store at `path` as an in-memory image; `None` when this process has
/// opened it through SQLite and reads it live instead.
pub(super) fn read(store: &'static str, path: &Path) -> Result<Option<Connection>, StoreError> {
    crate::fsx::outside_sqlite(path, || copy(store, path)).transpose()
}
/// The `user_version` the store at `path` holds as of its last committed
/// transaction; `None` when this process has opened it through SQLite and
/// reads it live instead. Neither the file nor its log is held in memory:
/// the header is read, then the log's frames one at a time, keeping the
/// last committed image of page 1.
pub(super) fn user_version(store: &'static str, path: &Path) -> Result<Option<u32>, StoreError> {
    crate::fsx::outside_sqlite(path, || stable_user_version(store, path)).transpose()
}
/// Offset of `user_version` in page 1 (the database header).
const USER_VERSION: usize = 60;
fn io(store: &'static str, at: &Path) -> impl Fn(std::io::Error) -> StoreError {
    let at = at.to_path_buf();
    move |e| StoreError::invalid(store, &at, e.to_string())
}
fn stable_user_version(store: &'static str, path: &Path) -> Result<u32, StoreError> {
    let wal_path = sidecar(path, "-wal");
    let journal = sidecar(path, "-journal");
    let invalid = || {
        StoreError::invalid(
            store,
            path,
            "invalid SQLite/WAL header; retry after the writer completes recovery",
        )
    };
    for _ in 0..8 {
        let header = head(path, 100).map_err(io(store, path))?;
        let log = head(&wal_path, 32).map_err(io(store, &wal_path))?;
        if any_nonzero(&journal).map_err(io(store, &journal))? {
            return Err(StoreError::invalid(
                store,
                path,
                "rollback recovery is pending; inspect after the writing operation completes",
            ));
        }
        let mut version = match header.len() {
            0 => 0,
            100 if &header[..16] == b"SQLite format 3\0" => be(&header[USER_VERSION..]),
            _ => return Err(invalid()),
        };
        if !log.is_empty() {
            let (big, size, mut sum) = wal_header(&log).ok_or_else(invalid)?;
            let mut wal = std::fs::File::open(&wal_path).map_err(io(store, &wal_path))?;
            let mut frame = vec![0_u8; size + 24];
            let mut skip = [0_u8; 32];
            wal.read_exact(&mut skip).map_err(io(store, &wal_path))?;
            let mut pending = None;
            while wal.read_exact(&mut frame).is_ok() {
                if frame[8..16] != log[16..24] || be(&frame) == 0 {
                    break;
                }
                let next = checksum(&frame[24..], big, checksum(&frame[..8], big, sum));
                if next != (be(&frame[16..]), be(&frame[20..])) {
                    break;
                }
                sum = next;
                if be(&frame) == 1 {
                    pending = Some(be(&frame[24 + USER_VERSION..]));
                }
                if be(&frame[4..]) != 0
                    && let Some(committed) = pending.take()
                {
                    version = committed;
                }
            }
        }
        if header == head(path, 100).map_err(io(store, path))?
            && log == head(&wal_path, 32).map_err(io(store, &wal_path))?
        {
            return Ok(version);
        }
    }
    Err(StoreError::invalid(
        store,
        path,
        "state changed during inspection; retry the read",
    ))
}
/// The first `len` bytes of the file at `path`, fewer when it is shorter;
/// empty when it does not exist.
fn head(path: &Path, len: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    match std::fs::File::open(path) {
        Ok(file) => file.take(len).read_to_end(&mut bytes).map(|_| bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(bytes),
        Err(e) => Err(e),
    }
}
/// Whether the file at `path` holds any non-zero byte, read in pieces.
fn any_nonzero(path: &Path) -> std::io::Result<bool> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let mut buf = [0_u8; 8192];
    loop {
        match file.read(&mut buf)? {
            0 => return Ok(false),
            n if buf[..n].iter().any(|b| *b != 0) => return Ok(true),
            _ => {}
        }
    }
}
/// A valid write-ahead log header's byte order, page size and running
/// checksum; `None` when it is not one.
fn wal_header(wal: &[u8]) -> Option<(bool, usize, (u32, u32))> {
    if wal.len() < 32 {
        return None;
    }
    let magic = be(wal);
    if !matches!(magic, 0x377f0682 | 0x377f0683) || be(&wal[4..]) != 3_007_000 {
        return None;
    }
    let big = magic & 1 != 0;
    let size = be(&wal[8..]) as usize;
    if !(512..=65536).contains(&size) || !size.is_power_of_two() {
        return None;
    }
    let sum = checksum(&wal[..24], big, (0, 0));
    (sum == (be(&wal[24..]), be(&wal[28..]))).then_some((big, size, sum))
}
fn copy(store: &'static str, path: &Path) -> Result<Connection, StoreError> {
    let wal_path = sidecar(path, "-wal");
    let journal = sidecar(path, "-journal");
    for _ in 0..8 {
        let main = bytes(store, path)?;
        let wal = bytes(store, &wal_path)?;
        let rollback = bytes(store, &journal)?;
        if main != bytes(store, path)?
            || wal != bytes(store, &wal_path)?
            || rollback != bytes(store, &journal)?
        {
            continue;
        }
        if rollback.iter().any(|b| *b != 0) {
            return Err(StoreError::invalid(
                store,
                path,
                "rollback recovery is pending; inspect after the writing operation completes",
            ));
        }
        let image = fold(store, path, main, &wal)?;
        let sql = StoreError::sqlite(store, path);
        let mut conn = Connection::open_in_memory().map_err(&sql)?;
        conn.pragma_update(None, "temp_store", "MEMORY")
            .map_err(&sql)?;
        conn.deserialize_read_exact(
            super::rusqlite::MAIN_DB,
            image.as_slice(),
            image.len(),
            false,
        )
        .map_err(&sql)?;
        return Ok(conn);
    }
    Err(StoreError::invalid(
        store,
        path,
        "state changed during inspection; retry the read",
    ))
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
    let invalid = || {
        StoreError::invalid(
            store,
            path,
            "invalid SQLite/WAL snapshot; retry after the writer completes recovery",
        )
    };
    if main.len() < 100 || &main[..16] != b"SQLite format 3\0" {
        return Err(invalid());
    }
    if !wal.is_empty() {
        let (big, size, mut sum) = wal_header(wal).ok_or_else(invalid)?;
        let mut pending = Vec::new();
        for frame in wal[32..].chunks_exact(size + 24) {
            if frame[8..16] != wal[16..24] {
                break;
            }
            let pg = be(frame) as usize;
            if pg == 0 {
                break;
            }
            let next = checksum(&frame[24..], big, checksum(&frame[..8], big, sum));
            if next != (be(&frame[16..]), be(&frame[20..])) {
                break;
            }
            sum = next;
            pending.push((pg, &frame[24..]));
            let pages = be(&frame[4..]) as usize;
            if pages != 0 {
                let length = pages.checked_mul(size).ok_or_else(invalid)?;
                if length > main.len().saturating_add(wal.len()) {
                    return Err(invalid());
                }
                main.resize(length, 0);
                for (pg, data) in pending.drain(..) {
                    if pg <= pages {
                        let offset = (pg - 1).checked_mul(size).ok_or_else(invalid)?;
                        main[offset..offset + size].copy_from_slice(data);
                    }
                }
            }
        }
    }
    if main.len() < 100 {
        return Err(invalid());
    }
    // The WAL has already been applied; the deserialized image has no disk journal.
    main[18] = 1;
    main[19] = 1;
    Ok(main)
}
