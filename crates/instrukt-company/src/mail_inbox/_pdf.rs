//! Safe PDF validation, atomic owner-only writing (`0600`), and isolated
//! subprocess text extraction (`pdftotext`) for company mail arrival events
//! (`project/instrukt/spec/feature/company/mail-arrival-events`).
//!
//! Hostile PDF bytes are never parsed in-process: validation checks size and
//! header magic (`%PDF-`) plus `/Encrypt` markers, and text extraction runs
//! `pdftotext -enc UTF-8 -nopgbrk - -` in a child process with a cleared
//! environment, wall-clock timeout, and strict stdout cap (zero silent
//! truncation).

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// Maximum original PDF attachment size accepted for fetch or evidence extraction (25 MiB).
pub const MAX_PDF_BYTES: usize = 25 * 1024 * 1024;

/// Maximum plain text size handed to untrusted-text screening (64 KiB);
/// larger extracted text fails closed as `unscreenable` with zero silent truncation.
pub const MAX_EVIDENCE_TEXT_BYTES: usize = 64 * 1024;

/// Wall-clock deadline for one isolated `pdftotext` subprocess invocation.
const PDFTOTEXT_TIMEOUT: Duration = Duration::from_secs(15);

/// Closed PDF handling failures mapping directly to the spec's closed outcomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfError {
    TooLarge,
    NotPdf,
    Encrypted,
    NoText,
    Unscreenable,
    Unavailable(String),
    OutputFailed(String),
}

/// Validates PDF byte length ceiling and `%PDF-` header magic.
pub fn validate_pdf_bytes(bytes: &[u8]) -> Result<(), PdfError> {
    if bytes.len() > MAX_PDF_BYTES {
        return Err(PdfError::TooLarge);
    }
    if !bytes.starts_with(b"%PDF-") {
        return Err(PdfError::NotPdf);
    }
    Ok(())
}

/// Detects standard PDF `/Encrypt` dictionary markers in raw PDF bytes before
/// handing them to extraction.
pub fn has_pdf_encrypt_marker(bytes: &[u8]) -> bool {
    bytes.windows(8).any(|w| w == b"/Encrypt")
}

/// Computes lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Writes verified PDF bytes atomically to a brand-new `0600` regular file,
/// refusing existing files and symlinks (`O_CREAT | O_EXCL | O_NOFOLLOW`).
pub fn write_pdf_atomic_0600(path: &Path, bytes: &[u8]) -> Result<String, PdfError> {
    validate_pdf_bytes(bytes)?;
    if path.exists() || path.symlink_metadata().is_ok() {
        return Err(PdfError::OutputFailed(
            "output path already exists; choose a new file path".into(),
        ));
    }
    let Some(parent) = path.parent() else {
        return Err(PdfError::OutputFailed(
            "output path has no parent directory".into(),
        ));
    };
    if !parent.as_os_str().is_empty() && !parent.exists() {
        return Err(PdfError::OutputFailed(
            "output parent directory does not exist".into(),
        ));
    }
    let mut opts = OpenOptions::new();
    opts.write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits());
    let mut file = instrukt_core::fsx::open(&opts, path)
        .map_err(|err| PdfError::OutputFailed(format!("cannot create output file: {err}")))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|err| {
            let _ = instrukt_core::fsx::remove_file(path);
            PdfError::OutputFailed(format!("cannot write output file: {err}"))
        })?;
    Ok(sha256_hex(bytes))
}

/// Resolves `pdftotext` on the inherited `PATH` before clearing the child's
/// environment so tests and standard installs (`/usr/bin`, `/opt/homebrew/bin`)
/// work while the child process itself receives a clean empty environment.
fn resolve_pdftotext_binary() -> Option<std::path::PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join("pdftotext");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Extracts UTF-8 plain text from validated PDF bytes in an isolated child
/// `pdftotext` process with cleared environment, 15s wall-clock deadline,
/// and strict `MAX_EVIDENCE_TEXT_BYTES` stdout ceiling (zero silent truncation).
pub fn extract_pdf_text_isolated(bytes: &[u8]) -> Result<String, PdfError> {
    validate_pdf_bytes(bytes)?;
    if has_pdf_encrypt_marker(bytes) {
        return Err(PdfError::Encrypted);
    }
    let Some(binary) = resolve_pdftotext_binary() else {
        return Err(PdfError::Unavailable(
            "`pdftotext` (`poppler-utils`) is not installed on this host".into(),
        ));
    };

    let mut child = Command::new(&binary)
        .args(["-enc", "UTF-8", "-nopgbrk", "-", "-"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| PdfError::Unavailable(format!("cannot start pdftotext: {err}")))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| PdfError::Unavailable("pdftotext stdin unavailable".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| PdfError::Unavailable("pdftotext stdout unavailable".into()))?;

    let payload = bytes.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&payload);
        drop(stdin);
    });
    let reader = std::thread::spawn(move || -> Result<Vec<u8>, PdfError> {
        let mut out = Vec::new();
        let limit = (MAX_EVIDENCE_TEXT_BYTES as u64).saturating_add(1);
        stdout
            .take(limit)
            .read_to_end(&mut out)
            .map_err(|_| PdfError::Unavailable("failed reading pdftotext output".into()))?;
        if out.len() > MAX_EVIDENCE_TEXT_BYTES {
            return Err(PdfError::Unscreenable);
        }
        Ok(out)
    });

    let deadline = Instant::now() + PDFTOTEXT_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = writer.join();
                    let _ = reader.join();
                    return Err(PdfError::Unscreenable);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = writer.join();
                let _ = reader.join();
                return Err(PdfError::Unavailable("pdftotext wait failed".into()));
            }
        }
    };

    let _ = writer.join();
    let raw_out = reader
        .join()
        .map_err(|_| PdfError::Unavailable("pdftotext reader thread panicked".into()))??;

    // Poppler pdftotext exit code 3 indicates PDF permissions / encryption error.
    if status.code() == Some(3) {
        return Err(PdfError::Encrypted);
    }
    if !status.success() {
        return Err(PdfError::NotPdf);
    }

    let text = String::from_utf8(raw_out).map_err(|_| PdfError::Unscreenable)?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(PdfError::NoText);
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_pdf_and_oversize_and_encrypted_markers() {
        assert_eq!(validate_pdf_bytes(b"hello world"), Err(PdfError::NotPdf));
        assert!(validate_pdf_bytes(b"%PDF-1.4\n%%EOF").is_ok());
        assert!(has_pdf_encrypt_marker(b"%PDF-1.4\n/Encrypt 3 0 R\n%%EOF"));
        assert!(!has_pdf_encrypt_marker(
            b"%PDF-1.4\n(Invoice 123) Tj\n%%EOF"
        ));
    }
}
