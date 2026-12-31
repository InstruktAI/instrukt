//! Guarded home backup restore: fail-fast identity/confirmation/extension
//! checks, multi-volume headroom enforcement, same-filesystem `0700` staging,
//! manual `fsx`-admitted extraction, full `PRAGMA integrity_check`, live-home
//! lock guard, leaf-inclusive destination confinement, and rollback-preserving
//! swap (`project/instrukt/spec/feature/runner/home-backup`).

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, IsTerminal as _, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use instrukt_core::config::BackupConfig;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::machine::{MachineId, existing_machine_id};
use zeroize::Zeroizing;

use super::_archive::{ARCHIVE_EXTENSION, StagingDir};
use super::_locks::acquire_live_home_locks;
use super::_snapshot::{
    HEADROOM_FLOOR_BYTES, available_bytes, confine_path, existing_ancestor, is_sqlite_filename,
};
use super::_storage::S3Storage;
use super::BackupError;
use crate::installation::MigrationSources;

/// Re-check available disk headroom every 16 MiB written during extraction.
const EXTRACTION_HEADROOM_INTERVAL_BYTES: u64 = 16 * 1024 * 1024;
const SQLITE_SIDECAR_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// How the operator supplies the `age` private identity for restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityInput {
    /// Path to an `age` private identity file on disk.
    Path(PathBuf),
    /// Read the `age` private identity from standard input (`--identity -`).
    Stdin,
    /// Prompt interactively with echo off (refuses fail-closed non-interactively).
    Prompt,
}

/// Parameters for `instrukt backup restore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOptions {
    pub from: Option<String>,
    pub machine: Option<MachineId>,
    pub into: Option<PathBuf>,
    pub identity: IdentityInput,
    pub yes: bool,
}

/// Summary of a completed restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub generation: String,
    pub target: PathBuf,
    pub live_home: bool,
    pub restored_files: usize,
    pub verified_databases: usize,
    /// The upgrade boundary's notices on a live-home restore: the backup it
    /// took and each completed migration.
    pub notices: Vec<String>,
}

struct StagedFile {
    rel: PathBuf,
    staged_path: PathBuf,
    in_state_volume: bool,
    is_db: bool,
}

enum SwapStep {
    MovedExisting { dest: PathBuf, trash: PathBuf },
    PlacedNew { dest: PathBuf },
    MovedSidecar { sidecar: PathBuf, trash: PathBuf },
}

/// Resolve the declarations against the swapped home, which may not have existed before.
pub type MigrationFactory<'a> = &'a dyn Fn(&Home) -> Result<MigrationSources, BackupError>;

/// Executes a guarded restore according to `options`.
pub fn restore(
    home: &Home,
    options: &RestoreOptions,
    migrations: MigrationFactory<'_>,
    company: Option<&dyn crate::interfaces::CompanyPorts>,
    meter: &instrukt_outside::CallMeter,
) -> Result<RestoreReport, BackupError> {
    let cfg = super::admitted_backup_config(home)?;
    let storage = S3Storage::with_meter(&cfg, meter.clone(), "backup.restore");
    restore_with_storage(
        home,
        &cfg,
        &storage,
        options,
        HEADROOM_FLOOR_BYTES,
        migrations,
        company,
    )
}

fn restore_with_storage(
    home: &Home,
    _cfg: &BackupConfig,
    storage: &S3Storage,
    options: &RestoreOptions,
    headroom_floor_bytes: u64,
    migrations: MigrationFactory<'_>,
    company: Option<&dyn crate::interfaces::CompanyPorts>,
) -> Result<RestoreReport, BackupError> {
    let started = Instant::now();

    // 1. Validate explicit `--from` archive extension before any S3 call or staging.
    if let Some(ref key) = options.from {
        validate_archive_extension(key)?;
    }

    // 2. Check confirmation capability before S3/staging so non-interactive
    //    sessions without `--yes` fail closed immediately.
    if !options.yes && !confirmation_tty_available(&options.identity) {
        return Err(BackupError::ConfirmationRequired);
    }

    // 3. Acquire and parse the age private identity before S3/staging.
    let identity = load_identity(&options.identity)?;

    // 4. Resolve target generation key.
    let selected_key = resolve_target_key(home, storage, options)?;
    validate_archive_extension(&selected_key)?;

    // 5. Canonicalize destination and compare against active INSTRUKT_HOME.
    let raw_dest = options.into.as_deref().unwrap_or(home.root());
    let canonical_home = canonical_via_existing_ancestor(home.root())?;
    let canonical_dest = canonical_via_existing_ancestor(raw_dest)?;
    let live_home = canonical_dest == canonical_home;

    // If destination already exists, it must be a directory (not a file).
    if let Ok(meta) = std::fs::symlink_metadata(&canonical_dest) {
        if meta.file_type().is_symlink() {
            return Err(BackupError::Unconfined {
                path: canonical_dest,
            });
        }
        if !meta.is_dir() {
            return Err(BackupError::RestoreInvalidTarget {
                path: canonical_dest,
                reason: "target exists and is not a directory".into(),
            });
        }
    }

    let resolved_state = resolve_state_target(home, &canonical_dest, live_home)?;
    let dest_staging_parent = if canonical_dest.exists() {
        canonical_dest.clone()
    } else {
        existing_ancestor(&canonical_dest)?
    };
    let state_existing_parent = existing_ancestor(&resolved_state)?;
    let dest_dev = device_id(&dest_staging_parent)?;
    let state_dev = device_id(&state_existing_parent)?;
    let separate_state_volume = state_dev != dest_dev;

    // 6. HEAD target object and verify headroom across every target filesystem
    //    BEFORE creating any staging directory.
    let encrypted_size = storage.head_object(&selected_key)?;
    let required_bytes = headroom_floor_bytes.saturating_add(encrypted_size.saturating_mul(4));
    check_volume_headroom(&dest_staging_parent, required_bytes)?;
    if separate_state_volume {
        check_volume_headroom(&state_existing_parent, required_bytes)?;
    }

    // 7. Create owner-only (0700) same-filesystem staging directories (RAII drop).
    let dest_staging = StagingDir::create(&dest_staging_parent, ".backup-restore-staging-")?;
    let state_staging = if separate_state_volume {
        Some(StagingDir::create(
            &state_existing_parent,
            ".backup-restore-staging-",
        )?)
    } else {
        None
    };

    // 8. Download encrypted archive into staging, decrypt, and manually extract
    //    via fsx while rejecting unsafe paths/types and enforcing headroom.
    let archive_path = dest_staging.path().join("archive.tar.zst.age");
    storage.download_object(&selected_key, &archive_path)?;

    let dest_tree_root = dest_staging.path().join("tree");
    fsx::create_dir_all(&dest_tree_root).map_err(|source| BackupError::Io {
        path: dest_tree_root.clone(),
        source,
    })?;
    let state_tree_root = if let Some(ref st_dir) = state_staging {
        let root = st_dir.path().join("tree");
        fsx::create_dir_all(&root).map_err(|source| BackupError::Io {
            path: root.clone(),
            source,
        })?;
        Some(root)
    } else {
        None
    };

    let extracted = extract_encrypted_archive(
        &archive_path,
        &identity,
        &dest_tree_root,
        state_tree_root.as_deref(),
        &dest_staging_parent,
        &state_existing_parent,
        headroom_floor_bytes,
    )?;

    // Drop downloaded ciphertext immediately to free staging space.
    let _ = fsx::remove_file(&archive_path);

    // 9. Run full PRAGMA integrity_check on EVERY restored SQLite database in
    //    staging BEFORE confirmation, lock acquisition, or destination touch.
    let mut verified_databases = 0usize;
    for file in &extracted.files {
        if file.is_db {
            instrukt_core::state_db::integrity_check(&file.staged_path).map_err(|err| {
                BackupError::Database {
                    path: file.rel.clone(),
                    detail: err.to_string(),
                }
            })?;
            verified_databases += 1;
        }
    }

    // 10. Unconditional overwrite confirmation unless `--yes`.
    if !options.yes {
        confirm_overwrite(&selected_key, &canonical_dest, &options.identity)?;
    }

    // 11. Live-home lock guard (held across the entire destination swap).
    let mut live_locks = if live_home {
        Some(acquire_live_home_locks(
            home,
            &canonical_dest,
            &resolved_state,
            &extracted.companies,
            &extracted.known_issues,
        )?)
    } else {
        None
    };

    // 12. Ensure destination root exists (only now that confirmation & locks
    //     succeeded) and enforce leaf-inclusive confinement on every restored
    //     path and its SQLite sidecars AFTER locks are held.
    if !canonical_dest.exists() {
        fsx::create_dir_all(&canonical_dest).map_err(|source| BackupError::Io {
            path: canonical_dest.clone(),
            source,
        })?;
        fsx::set_permissions(&canonical_dest, std::fs::Permissions::from_mode(0o700)).map_err(
            |source| BackupError::Io {
                path: canonical_dest.clone(),
                source,
            },
        )?;
    }
    let final_dest = canonical_dest
        .canonicalize()
        .map_err(|source| BackupError::Io {
            path: canonical_dest.clone(),
            source,
        })?;
    let final_state = if resolved_state.exists() {
        resolved_state
            .canonicalize()
            .map_err(|source| BackupError::Io {
                path: resolved_state.clone(),
                source,
            })?
    } else {
        final_dest.join("state")
    };

    let planned_swaps = plan_confined_swaps(&final_dest, &final_state, &extracted.files)?;

    // 13. Rollback-preserving swap into destination.
    execute_rollback_swap(
        &selected_key,
        &final_dest,
        &final_state,
        separate_state_volume,
        &planned_swaps,
    )?;

    // 14. The upgrade boundary on what the restore brought back into the
    //     live home, under the runner, installation and backup locks; an
    //     alternate target keeps the archived schemas as they were.
    let mut notices = Vec::new();
    if let Some(locks) = live_locks.as_mut() {
        locks.enter_upgrade(&final_dest, &final_state);
        notices = migrations(home)?
            .migrate(home, company, jiff::Timestamp::now())
            .map_err(|error| BackupError::Upgrade(Box::new(error)))?
            .notices;
    }

    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::info!(
        event = "backup_restore_completed",
        generation = %selected_key,
        target = %final_dest.display(),
        live_home,
        restored_files = planned_swaps.len(),
        verified_databases,
        elapsed_ms,
        "home backup restore completed"
    );

    Ok(RestoreReport {
        generation: selected_key,
        target: final_dest,
        live_home,
        restored_files: planned_swaps.len(),
        verified_databases,
        notices,
    })
}

fn validate_archive_extension(key: &str) -> Result<(), BackupError> {
    if !key.ends_with(ARCHIVE_EXTENSION) {
        return Err(BackupError::UnsupportedArchiveFormat {
            key: key.to_owned(),
            expected_extension: ARCHIVE_EXTENSION,
        });
    }
    Ok(())
}

fn confirmation_tty_available(identity: &IdentityInput) -> bool {
    if *identity == IdentityInput::Stdin {
        std::io::stderr().is_terminal() && open_controlling_tty().is_ok()
    } else {
        std::io::stdin().is_terminal()
    }
}

fn open_controlling_tty() -> std::io::Result<File> {
    let file = File::open("/dev/tty")?;
    if !file.is_terminal() {
        return Err(std::io::Error::other("/dev/tty is not a terminal"));
    }
    Ok(file)
}

fn confirm_overwrite(
    generation: &str,
    dest: &Path,
    identity: &IdentityInput,
) -> Result<(), BackupError> {
    let prompt = format!(
        "Restore `{generation}` into `{}`? Existing files may be replaced. [y/N]: ",
        dest.display()
    );
    let mut stderr = std::io::stderr();
    stderr
        .write_all(prompt.as_bytes())
        .and_then(|()| stderr.flush())
        .map_err(|source| BackupError::Io {
            path: PathBuf::from("stderr"),
            source,
        })?;
    let answer = if *identity == IdentityInput::Stdin || !std::io::stdin().is_terminal() {
        let tty = open_controlling_tty().map_err(|_| BackupError::ConfirmationRequired)?;
        let mut reader = BufReader::new(tty);
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|source| BackupError::Io {
                path: PathBuf::from("/dev/tty"),
                source,
            })?;
        line
    } else {
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|source| BackupError::Io {
                path: PathBuf::from("stdin"),
                source,
            })?;
        line
    };
    let trimmed = answer.trim();
    if trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes") {
        Ok(())
    } else {
        Err(BackupError::RestoreDeclined)
    }
}

enum BackupIdentity {
    Pq(age::pq::Identity),
    ClassicX25519(age::x25519::Identity),
}

impl BackupIdentity {
    fn as_age_identity(&self) -> &dyn age::Identity {
        match self {
            Self::Pq(identity) => identity,
            Self::ClassicX25519(identity) => identity,
        }
    }
}

fn load_identity(input: &IdentityInput) -> Result<BackupIdentity, BackupError> {
    let raw: Zeroizing<String> = match input {
        IdentityInput::Path(path) => {
            if path.to_string_lossy().contains("AGE-SECRET-KEY-") {
                return Err(BackupError::InvalidIdentity(
                    "raw age secret keys are not accepted as command-line arguments; pass a path to an identity file via `--identity <path>` or pipe it via `--identity -`".into(),
                ));
            }
            let content = std::fs::read_to_string(path).map_err(|source| BackupError::Io {
                path: path.clone(),
                source,
            })?;
            Zeroizing::new(content)
        }
        IdentityInput::Stdin => {
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .map_err(|source| BackupError::Io {
                    path: PathBuf::from("stdin"),
                    source,
                })?;
            Zeroizing::new(buf)
        }
        IdentityInput::Prompt => {
            if !std::io::stdin().is_terminal() {
                return Err(BackupError::InvalidIdentity(
                    "cannot prompt for age identity in a non-interactive session; pass `--identity <path>` or `--identity -`".into(),
                ));
            }
            let entered = rpassword::prompt_password("age private identity: ").map_err(|err| {
                BackupError::InvalidIdentity(format!("failed to read age identity from tty: {err}"))
            })?;
            Zeroizing::new(entered)
        }
    };
    parse_age_identity(&raw)
}

fn parse_age_identity(raw: &str) -> Result<BackupIdentity, BackupError> {
    let mut found: Option<BackupIdentity> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parsed = if let Ok(pq) = trimmed.parse::<age::pq::Identity>() {
            BackupIdentity::Pq(pq)
        } else if let Ok(classic) = trimmed.parse::<age::x25519::Identity>() {
            BackupIdentity::ClassicX25519(classic)
        } else {
            return Err(BackupError::InvalidIdentity(
                "identity input does not contain a valid age secret key".into(),
            ));
        };
        if found.is_some() {
            return Err(BackupError::InvalidIdentity(
                "identity input contains multiple keys; supply one age identity".into(),
            ));
        }
        found = Some(parsed);
    }
    found.ok_or_else(|| {
        BackupError::InvalidIdentity("identity input did not contain an age secret key".into())
    })
}

fn resolve_target_key(
    home: &Home,
    storage: &S3Storage,
    options: &RestoreOptions,
) -> Result<String, BackupError> {
    if let Some(ref key) = options.from {
        return Ok(key.clone());
    }
    let machine = match options.machine {
        Some(ref mid) => mid.clone(),
        None => existing_machine_id(home)?.ok_or_else(|| {
            BackupError::NoGenerationFound(
                "this home has no state/machine-id yet; pass `--machine <id>` or `--from <key>`"
                    .into(),
            )
        })?,
    };
    let generations = storage.list_generations(&machine)?;
    if let Some(newest_validated) = generations.iter().find(|g| g.validated) {
        return Ok(newest_validated.key.clone());
    }
    if generations.is_empty() {
        return Err(BackupError::NoGenerationFound(format!(
            "no backup generations found for machine `{machine}`"
        )));
    }
    Err(BackupError::NoGenerationFound(format!(
        "no validated backup generation found for machine `{machine}`; pass `--from <key>` to restore an unvalidated generation explicitly"
    )))
}

fn canonical_via_existing_ancestor(path: &Path) -> Result<PathBuf, BackupError> {
    match path.canonicalize() {
        Ok(canon) => Ok(canon),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // Reject a dangling symlink at `path` itself.
            if let Ok(meta) = std::fs::symlink_metadata(path)
                && meta.file_type().is_symlink()
            {
                return Err(BackupError::Unconfined {
                    path: path.to_path_buf(),
                });
            }
            let mut tail = Vec::new();
            let mut cursor = path.to_path_buf();
            while !cursor.exists() {
                if let Ok(meta) = std::fs::symlink_metadata(&cursor)
                    && meta.file_type().is_symlink()
                {
                    return Err(BackupError::Unconfined { path: cursor });
                }
                let Some(name) = cursor.file_name() else {
                    return Err(BackupError::Io {
                        path: path.to_path_buf(),
                        source: err,
                    });
                };
                tail.push(name.to_os_string());
                let Some(parent) = cursor.parent() else {
                    return Err(BackupError::Io {
                        path: path.to_path_buf(),
                        source: err,
                    });
                };
                cursor = parent.to_path_buf();
            }
            let mut base = cursor.canonicalize().map_err(|source| BackupError::Io {
                path: cursor,
                source,
            })?;
            for part in tail.into_iter().rev() {
                base.push(part);
            }
            Ok(base)
        }
        Err(source) => Err(BackupError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn resolve_state_target(
    home: &Home,
    canonical_dest: &Path,
    live_home: bool,
) -> Result<PathBuf, BackupError> {
    let candidate = if live_home {
        home.state_dir()
    } else {
        canonical_dest.join("state")
    };
    canonical_via_existing_ancestor(&candidate)
}

fn device_id(path: &Path) -> Result<u64, BackupError> {
    let meta = std::fs::metadata(path).map_err(|source| BackupError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(meta.dev())
}

fn check_volume_headroom(volume_path: &Path, required_bytes: u64) -> Result<(), BackupError> {
    let available = available_bytes(volume_path)?;
    if available < required_bytes {
        return Err(BackupError::InsufficientDiskSpace {
            path: volume_path.to_path_buf(),
            available_bytes: available,
            required_bytes,
        });
    }
    Ok(())
}

struct ExtractedTree {
    files: Vec<StagedFile>,
    companies: BTreeSet<String>,
    known_issues: BTreeSet<String>,
}

fn extract_encrypted_archive(
    archive_path: &Path,
    identity: &BackupIdentity,
    dest_tree_root: &Path,
    state_tree_root: Option<&Path>,
    dest_volume: &Path,
    state_volume: &Path,
    headroom_floor_bytes: u64,
) -> Result<ExtractedTree, BackupError> {
    let file = File::open(archive_path).map_err(|source| BackupError::Io {
        path: archive_path.to_path_buf(),
        source,
    })?;
    let decryptor = age::Decryptor::new(BufReader::new(file))
        .map_err(|err| BackupError::Encryption(format!("invalid age archive header: {err}")))?;
    let age_reader = decryptor
        .decrypt(std::iter::once(identity.as_age_identity()))
        .map_err(|err| BackupError::Encryption(format!("age decryption failed: {err}")))?;
    let zstd_reader = zstd::stream::read::Decoder::new(age_reader)
        .map_err(|err| BackupError::Archive(format!("zstd decompression init failed: {err}")))?;
    let mut tar_archive = tar::Archive::new(zstd_reader);

    let mut files = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut companies = BTreeSet::new();
    let mut known_issues = BTreeSet::new();
    let mut bytes_since_headroom_check = 0u64;

    let entries = tar_archive
        .entries()
        .map_err(|err| BackupError::Archive(format!("failed reading tar entries: {err}")))?;
    for entry_res in entries {
        let mut entry =
            entry_res.map_err(|err| BackupError::Archive(format!("malformed tar entry: {err}")))?;
        let entry_type = entry.header().entry_type();
        if !matches!(
            entry_type,
            tar::EntryType::Regular | tar::EntryType::Directory
        ) {
            return Err(BackupError::UnsafeArchiveEntry {
                path: entry
                    .path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| "<unreadable>".into()),
                reason: format!("disallowed archive entry type `{entry_type:?}`"),
            });
        }

        let raw_path = entry
            .path()
            .map_err(|err| BackupError::Archive(format!("unreadable tar entry path: {err}")))?
            .into_owned();
        let rel = validate_archive_rel_path(&raw_path)?;

        record_staged_scopes(&rel, &mut companies, &mut known_issues);

        let (staged_path, in_state_volume) = if let Some(st_root) = state_tree_root
            && let Ok(sub) = rel.strip_prefix("state")
        {
            (st_root.join(sub), true)
        } else {
            (dest_tree_root.join(&rel), false)
        };

        if entry_type == tar::EntryType::Directory {
            fsx::create_dir_all(&staged_path).map_err(|source| BackupError::Io {
                path: staged_path.clone(),
                source,
            })?;
            continue;
        }

        if !seen_paths.insert(rel.clone()) {
            return Err(BackupError::UnsafeArchiveEntry {
                path: rel.display().to_string(),
                reason: "duplicate file entry in archive".into(),
            });
        }

        if let Some(parent) = staged_path.parent() {
            fsx::create_dir_all(parent).map_err(|source| BackupError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let mut open_opts = OpenOptions::new();
        open_opts.create_new(true).write(true).mode(0o600);
        let mut out_file =
            fsx::open(&open_opts, &staged_path).map_err(|source| BackupError::Io {
                path: staged_path.clone(),
                source,
            })?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = entry.read(&mut buf).map_err(|err| {
                BackupError::Archive(format!("failed extracting `{}`: {err}", rel.display()))
            })?;
            if n == 0 {
                break;
            }
            out_file
                .write_all(&buf[..n])
                .map_err(|source| BackupError::Io {
                    path: staged_path.clone(),
                    source,
                })?;
            bytes_since_headroom_check += n as u64;
            if bytes_since_headroom_check >= EXTRACTION_HEADROOM_INTERVAL_BYTES {
                bytes_since_headroom_check = 0;
                let vol = if in_state_volume {
                    state_volume
                } else {
                    dest_volume
                };
                check_volume_headroom(vol, headroom_floor_bytes)?;
            }
        }
        out_file.sync_all().map_err(|source| BackupError::Io {
            path: staged_path.clone(),
            source,
        })?;
        fsx::set_permissions(&staged_path, std::fs::Permissions::from_mode(0o600)).map_err(
            |source| BackupError::Io {
                path: staged_path.clone(),
                source,
            },
        )?;

        let is_db = rel
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_sqlite_filename);
        files.push(StagedFile {
            rel,
            staged_path,
            in_state_volume,
            is_db,
        });
    }

    Ok(ExtractedTree {
        files,
        companies,
        known_issues,
    })
}

fn validate_archive_rel_path(raw: &Path) -> Result<PathBuf, BackupError> {
    if raw.is_absolute() {
        return Err(BackupError::UnsafeArchiveEntry {
            path: raw.display().to_string(),
            reason: "absolute paths are forbidden in backup archives".into(),
        });
    }
    let mut normalized = PathBuf::new();
    for comp in raw.components() {
        match comp {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BackupError::UnsafeArchiveEntry {
                    path: raw.display().to_string(),
                    reason: "path traversal or root component is forbidden in backup archives"
                        .into(),
                });
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(BackupError::UnsafeArchiveEntry {
            path: raw.display().to_string(),
            reason: "empty path in backup archive".into(),
        });
    }
    Ok(normalized)
}

fn record_staged_scopes(
    rel: &Path,
    companies: &mut BTreeSet<String>,
    known_issues: &mut BTreeSet<String>,
) {
    let parts: Vec<&str> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    if parts.first() == Some(&"companies")
        && let Some(company) = parts.get(1)
    {
        companies.insert((*company).to_owned());
    }
    if parts.first() == Some(&"state")
        && parts.get(1) == Some(&"known-issues")
        && let Some(file) = parts.get(2)
        && let Some(stem) = Path::new(file).file_stem().and_then(|s| s.to_str())
        && !stem.is_empty()
    {
        known_issues.insert(stem.to_owned());
    }
}

struct PlannedSwap<'a> {
    staged: &'a StagedFile,
    dest: PathBuf,
    sidecars: Vec<PathBuf>,
}

fn plan_confined_swaps<'a>(
    final_dest: &Path,
    final_state: &Path,
    files: &'a [StagedFile],
) -> Result<Vec<PlannedSwap<'a>>, BackupError> {
    let mut out = Vec::with_capacity(files.len());
    for file in files {
        let (owning_root, sub_rel) = match file.rel.strip_prefix("state") {
            Ok(sub) if !sub.as_os_str().is_empty() => (final_state, sub),
            _ => (final_dest, file.rel.as_path()),
        };
        let dest = confine_path(owning_root, sub_rel)?;
        let mut sidecars = Vec::new();
        if file.is_db {
            let base_name = sub_rel
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| BackupError::Unconfined { path: dest.clone() })?;
            let sub_parent = sub_rel.parent().unwrap_or(Path::new(""));
            for suffix in SQLITE_SIDECAR_SUFFIXES {
                let sidecar_rel = sub_parent.join(format!("{base_name}{suffix}"));
                let confined_sidecar = confine_path(owning_root, &sidecar_rel)?;
                sidecars.push(confined_sidecar);
            }
        }
        out.push(PlannedSwap {
            staged: file,
            dest,
            sidecars,
        });
    }
    Ok(out)
}

fn execute_rollback_swap(
    generation_key: &str,
    final_dest: &Path,
    final_state: &Path,
    separate_state_volume: bool,
    swaps: &[PlannedSwap<'_>],
) -> Result<(), BackupError> {
    let mut dest_rollback = StagingDir::create(final_dest, ".backup-restore-rollback-")?;
    let mut state_rollback = if separate_state_volume {
        if !final_state.exists() {
            fsx::create_dir_all(final_state).map_err(|source| BackupError::Io {
                path: final_state.to_path_buf(),
                source,
            })?;
        }
        Some(StagingDir::create(
            final_state,
            ".backup-restore-rollback-",
        )?)
    } else {
        None
    };

    let mut journal: Vec<SwapStep> = Vec::new();
    let swap_result: Result<(), BackupError> = (|| {
        for (idx, item) in swaps.iter().enumerate() {
            if let Some(parent) = item.dest.parent() {
                fsx::create_dir_all(parent).map_err(|source| BackupError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
                if is_private_dir(&item.staged.rel) {
                    let _ = fsx::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
                }
            }

            let trash_root = if item.staged.in_state_volume {
                state_rollback
                    .as_ref()
                    .map_or(dest_rollback.path(), StagingDir::path)
            } else {
                dest_rollback.path()
            };

            if item.dest.exists() {
                let trash = trash_root.join(format!("old-{idx}"));
                fsx::rename(&item.dest, &trash).map_err(|source| BackupError::Io {
                    path: item.dest.clone(),
                    source,
                })?;
                journal.push(SwapStep::MovedExisting {
                    dest: item.dest.clone(),
                    trash,
                });
            }

            fsx::rename(&item.staged.staged_path, &item.dest).map_err(|source| {
                BackupError::Io {
                    path: item.dest.clone(),
                    source,
                }
            })?;
            journal.push(SwapStep::PlacedNew {
                dest: item.dest.clone(),
            });

            fsx::set_permissions(&item.dest, std::fs::Permissions::from_mode(0o600)).map_err(
                |source| BackupError::Io {
                    path: item.dest.clone(),
                    source,
                },
            )?;

            // Move pre-existing SQLite sidecars into same-filesystem rollback
            // trash AFTER the main DB rename succeeded (never unlink mid-swap).
            for (sidx, sidecar) in item.sidecars.iter().enumerate() {
                if sidecar.exists() {
                    let sidecar_trash = trash_root.join(format!("sidecar-{idx}-{sidx}"));
                    fsx::rename(sidecar, &sidecar_trash).map_err(|source| BackupError::Io {
                        path: sidecar.clone(),
                        source,
                    })?;
                    journal.push(SwapStep::MovedSidecar {
                        sidecar: sidecar.clone(),
                        trash: sidecar_trash,
                    });
                }
            }
        }
        Ok(())
    })();

    if let Err(err) = swap_result {
        let mut rollback_errors = Vec::new();
        for step in journal.into_iter().rev() {
            match step {
                SwapStep::MovedSidecar { sidecar, trash } => {
                    if let Err(rb_err) = fsx::rename(&trash, &sidecar) {
                        rollback_errors.push(format!(
                            "restore sidecar {} failed: {rb_err}",
                            sidecar.display()
                        ));
                    }
                }
                SwapStep::PlacedNew { dest } => {
                    if let Err(rb_err) = fsx::remove_file(&dest)
                        && rb_err.kind() != std::io::ErrorKind::NotFound
                    {
                        rollback_errors
                            .push(format!("remove staged {} failed: {rb_err}", dest.display()));
                    }
                }
                SwapStep::MovedExisting { dest, trash } => {
                    if let Err(rb_err) = fsx::rename(&trash, &dest) {
                        rollback_errors.push(format!(
                            "restore original {} failed: {rb_err}",
                            dest.display()
                        ));
                    }
                }
            }
        }

        let cause = match err {
            BackupError::RestoreSwapFailed { cause, .. } => cause,
            other => other.to_string(),
        };
        if rollback_errors.is_empty() {
            return Err(BackupError::RestoreSwapFailed {
                cause,
                rolled_back: true,
                key: generation_key.to_owned(),
                rollback_hint: "all destination files and SQLite sidecars were rolled back cleanly"
                    .into(),
            });
        }

        // Preserve rollback trash directories on disk so nothing is lost.
        dest_rollback.keep();
        let mut preserved = vec![dest_rollback.path().display().to_string()];
        if let Some(ref mut st_rb) = state_rollback {
            st_rb.keep();
            preserved.push(st_rb.path().display().to_string());
        }
        return Err(BackupError::RestoreSwapFailed {
            cause: format!("{cause}; rollback errors: {}", rollback_errors.join("; ")),
            rolled_back: false,
            key: generation_key.to_owned(),
            rollback_hint: format!(
                "partial state remains; rollback staging preserved at [{}]; re-run `instrukt backup restore --from {generation_key}` or extract into an alternate directory with `--into <dir>`",
                preserved.join(", ")
            ),
        });
    }

    // Swap committed cleanly: dropping rollback `StagingDir`s removes trash
    // and moved SQLite sidecars only now.
    Ok(())
}

fn is_private_dir(rel: &Path) -> bool {
    rel.starts_with("state") || rel.starts_with("companies")
}

#[cfg(test)]
mod tests {
    use super::*;
    use age::secrecy::ExposeSecret as _;

    const CLASSIC_TEST_SECRET: &str =
        "AGE-SECRET-KEY-1GQ9778VQXMMJVE8SK7J6VT8UJ4HDQAJUVSFCWCM02D8GEWQ72PVQ2Y5J33";

    #[test]
    fn parse_age_identity_accepts_pq_and_classic_and_rejects_multi_or_invalid() {
        let pq_id = age::pq::Identity::generate();
        let pq_text = pq_id.to_string();
        let pq_input = format!("# comment\n{}\n", pq_text.expose_secret());
        assert!(matches!(
            parse_age_identity(&pq_input),
            Ok(BackupIdentity::Pq(_))
        ));

        let classic_input = format!("# classic key\n{CLASSIC_TEST_SECRET}\n");
        assert!(matches!(
            parse_age_identity(&classic_input),
            Ok(BackupIdentity::ClassicX25519(_))
        ));

        let multi = format!("{}\n{CLASSIC_TEST_SECRET}\n", pq_text.expose_secret());
        assert!(matches!(
            parse_age_identity(&multi),
            Err(BackupError::InvalidIdentity(_))
        ));

        let invalid = parse_age_identity("not-a-valid-key");
        let Err(BackupError::InvalidIdentity(msg)) = invalid else {
            panic!("expected invalid identity error");
        };
        assert!(!msg.contains("not-a-valid-key"));
    }

    #[test]
    fn load_identity_rejects_raw_pq_secret_as_cli_path_without_echoing_key() {
        let pq_secret = age::pq::Identity::generate().to_string();
        let raw = pq_secret.expose_secret().to_owned();
        let err = load_identity(&IdentityInput::Path(PathBuf::from(&raw)));
        let Err(BackupError::InvalidIdentity(msg)) = err else {
            panic!("expected InvalidIdentity");
        };
        assert!(!msg.contains(&raw));
    }
}
