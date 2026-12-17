//! Filesystem capacity observation shared by runner admission and backup
//! headroom checks.

use std::io;
use std::path::Path;

/// Available unprivileged bytes on the filesystem containing `path`.
pub fn available_bytes(path: &Path) -> io::Result<u64> {
    let stat = rustix::fs::statvfs(path).map_err(io::Error::from)?;
    Ok(available_bytes_from_statvfs(
        stat.f_bavail,
        stat.f_frsize,
        stat.f_bsize,
    ))
}

fn available_bytes_from_statvfs(bavail: u64, frsize: u64, bsize: u64) -> u64 {
    let unit = if frsize > 0 { frsize } else { bsize };
    bavail.saturating_mul(unit)
}

#[cfg(test)]
mod tests {
    use super::available_bytes_from_statvfs;

    #[test]
    fn statvfs_available_bytes_prefers_frsize_falls_back_to_bsize_and_saturates() {
        assert_eq!(available_bytes_from_statvfs(10, 4096, 8192), 40_960);
        assert_eq!(available_bytes_from_statvfs(10, 0, 8192), 81_920);
        assert_eq!(available_bytes_from_statvfs(u64::MAX, 4096, 4096), u64::MAX);
    }
}
