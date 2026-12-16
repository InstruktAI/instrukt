//! Installation and live restore share one backup barrier. Finish and
//! verify every copy before any participant may convert live data.

use std::collections::BTreeSet;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::state_db;
use jiff::Timestamp;

use super::_participants::{Inspected, Work};
use super::{BackupStep, MigrationError, UnsafePath};

/// What the boundary did.
#[derive(Debug, Default)]
pub struct Upgraded {
    /// Whether anything migrated.
    pub migrated: bool,
    /// The backup's location and each completed migration.
    pub notices: Vec<String>,
}

pub(super) fn migrate(
    home: &Home,
    mut pending: Inspected<'_>,
    now: Timestamp,
) -> Result<Upgraded, MigrationError> {
    let work = pending.prepare(home)?;
    let mut notices = Vec::new();
    if work == Work::None {
        pending.cleanup(home, &mut notices);
        return Ok(Upgraded {
            migrated: false,
            notices,
        });
    }
    let backup = if work == Work::Live {
        let backup = back_up(home, now, &pending)?;
        notices.push(format!(
            "pre-migration backup written to {}",
            backup.display()
        ));
        Some(backup)
    } else {
        None
    };
    let mut completed = Vec::new();
    if let Err(source) = pending.migrate(home, &mut completed) {
        if let Some(backup) = backup {
            tracing::error!(
                event = "live_home_migration_failed",
                backup = %backup.display(),
                completed = completed.len(),
                error = %source,
                "a live-home migration failed after its pre-migration backup"
            );
            return Err(MigrationError::AfterBackup {
                backup,
                completed,
                source: Box::new(source),
            });
        }
        return Err(source);
    }
    notices.extend(completed);
    pending.cleanup(home, &mut notices);
    Ok(Upgraded {
        migrated: true,
        notices,
    })
}

fn back_up(
    home: &Home,
    now: Timestamp,
    pending: &Inspected<'_>,
) -> Result<PathBuf, MigrationError> {
    let backups_root = home.root().join("backups");
    ensure_owner_dir(&backups_root)?;
    let stamp = now.strftime("%Y%m%dT%H%M%SZ").to_string();
    let backup_dir = allocate_backup_dir(&backups_root, &stamp)?;

    let targets = pending.targets();
    let mut seen = BTreeSet::new();
    for document in targets.documents {
        if seen.insert(document.clone()) {
            copy_if_present(&document, &backup_destination(home, &backup_dir, &document))?;
        }
    }

    let mut seen = BTreeSet::new();
    for (name, source) in targets.inputs.into_iter().chain(targets.databases) {
        if !seen.insert(source.clone()) || std::fs::symlink_metadata(&source).is_err() {
            continue;
        }
        state_db::refuse_link(name, &source)?;
        let destination = backup_destination(home, &backup_dir, &source);
        if let Some(parent) = destination.parent() {
            ensure_owner_dir(parent)?;
        }
        let failed = |error| MigrationError::BackupStore {
            path: source.clone(),
            source: Box::new(error),
        };
        state_db::online_backup(&source, &destination).map_err(failed)?;
        state_db::quick_check(&destination).map_err(failed)?;
        pending.protect(&source, &destination)?;
        fsx::set_permissions(&destination, Permissions::from_mode(0o600)).map_err(|error| {
            MigrationError::BackupIo {
                step: BackupStep::Protect,
                path: destination.clone(),
                source: error,
            }
        })?;
    }
    tracing::info!(
        event = "pre_migration_backup",
        path = %backup_dir.display(),
        "the home was backed up before its migration"
    );
    Ok(backup_dir)
}

fn allocate_backup_dir(backups_root: &Path, stamp: &str) -> Result<PathBuf, MigrationError> {
    for attempt in 1u32..=1000 {
        let name = if attempt == 1 {
            format!("pre-migrate-{stamp}")
        } else {
            format!("pre-migrate-{stamp}-{attempt}")
        };
        let candidate = backups_root.join(name);
        if std::fs::symlink_metadata(&candidate).is_err() {
            ensure_owner_dir(&candidate)?;
            return Ok(candidate);
        }
    }
    Err(MigrationError::BackupName {
        root: backups_root.to_path_buf(),
    })
}

fn ensure_owner_dir(dir: &Path) -> Result<(), MigrationError> {
    let failed = |step| {
        move |source| MigrationError::BackupIo {
            step,
            path: dir.to_path_buf(),
            source,
        }
    };
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
        let reason = if meta.file_type().is_symlink() {
            Some(UnsafePath::SymbolicLink)
        } else if !meta.is_dir() {
            Some(UnsafePath::NotADirectory)
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(MigrationError::UnsafeBackupPath {
                path: dir.to_path_buf(),
                reason,
            });
        }
    } else {
        fsx::create_dir_all(dir).map_err(failed(BackupStep::Create))?;
    }
    fsx::set_permissions(dir, Permissions::from_mode(0o700)).map_err(failed(BackupStep::Protect))
}

fn copy_if_present(source: &Path, destination: &Path) -> Result<(), MigrationError> {
    let failed = |step| {
        move |error| MigrationError::BackupIo {
            step,
            path: source.to_path_buf(),
            source: error,
        }
    };
    let meta = match std::fs::symlink_metadata(source) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(failed(BackupStep::Inspect)(error)),
    };
    if meta.file_type().is_symlink() {
        return Err(MigrationError::UnsafeBackupPath {
            path: source.to_path_buf(),
            reason: UnsafePath::SymbolicLink,
        });
    }
    if let Some(parent) = destination.parent() {
        ensure_owner_dir(parent)?;
    }
    let bytes = std::fs::read(source).map_err(failed(BackupStep::Read))?;
    Ok(fsx::atomic_write_with_permissions(
        destination,
        &bytes,
        Permissions::from_mode(0o600),
    )?)
}

/// Where the backup keeps `source`: at its path below the home, or below
/// `state/` for a state directory kept elsewhere.
fn backup_destination(home: &Home, backup_dir: &Path, source: &Path) -> PathBuf {
    if let Ok(relative) = source.strip_prefix(home.root()) {
        return backup_dir.join(relative);
    }
    if let Ok(relative) = source.strip_prefix(home.state_dir()) {
        return backup_dir.join("state").join(relative);
    }
    backup_dir
        .join("state")
        .join(source.file_name().unwrap_or(source.as_os_str()))
}
