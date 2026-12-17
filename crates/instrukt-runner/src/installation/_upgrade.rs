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
use super::_rotation::{BackupGeneration, MAX_BACKUP_ATTEMPTS};
use super::{BackupStep, MigrationError, UnsafePath};

/// What the boundary did.
#[derive(Debug, Default)]
pub struct Upgraded {
    /// Whether anything migrated.
    pub migrated: bool,
    /// The backup's location and each completed migration.
    pub notices: Vec<String>,
    /// Fresh live-work snapshot eligible for predecessor retirement after
    /// healthy convergence (`None` when no live backup was written or earlier
    /// copies needed credential repair on this upgrade).
    pub(super) rotation_snapshot: Option<BackupGeneration>,
}

pub(super) fn migrate(
    home: &Home,
    mut pending: Inspected<'_>,
    now: Timestamp,
) -> Result<Upgraded, MigrationError> {
    let had_earlier_copies = pending.has_earlier_copies();
    let work = pending.prepare(home)?;
    let mut notices = Vec::new();
    if work == Work::None {
        pending.cleanup(home, &mut notices);
        return Ok(Upgraded {
            migrated: false,
            notices,
            rotation_snapshot: None,
        });
    }
    let backup = if work == Work::Live {
        let (generation, path) = back_up(home, now, &pending)?;
        notices.push(format!(
            "pre-migration backup written to {}",
            path.display()
        ));
        Some((generation, path))
    } else {
        None
    };
    let mut completed = Vec::new();
    if let Err(source) = pending.migrate(home, &mut completed) {
        if let Some((_, backup)) = backup {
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
    let rotation_snapshot = backup
        .filter(|_| !had_earlier_copies)
        .map(|(generation, _)| generation);
    Ok(Upgraded {
        migrated: true,
        notices,
        rotation_snapshot,
    })
}

fn back_up(
    home: &Home,
    now: Timestamp,
    pending: &Inspected<'_>,
) -> Result<(BackupGeneration, PathBuf), MigrationError> {
    let backups_root = home.root().join("backups");
    ensure_owner_dir(&backups_root)?;
    let (generation, backup_dir) = allocate_backup_dir(&backups_root, now)?;

    let targets = pending.targets();
    let mut seen = BTreeSet::new();
    for document in targets.documents {
        if seen.insert(document.clone()) {
            copy_if_present(&document, &backup_destination(home, &backup_dir, &document))?;
        }
    }

    let mut seen = BTreeSet::new();
    for (name, source) in targets.inputs.into_iter().chain(targets.databases) {
        if !seen.insert(source.clone()) {
            continue;
        }
        match std::fs::symlink_metadata(&source) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(MigrationError::BackupIo {
                    step: BackupStep::Inspect,
                    path: source,
                    source: error,
                });
            }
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
    Ok((generation, backup_dir))
}

fn allocate_backup_dir(
    backups_root: &Path,
    now: Timestamp,
) -> Result<(BackupGeneration, PathBuf), MigrationError> {
    for attempt in 1u32..=MAX_BACKUP_ATTEMPTS {
        let Some(generation) = BackupGeneration::new(now, attempt) else {
            break;
        };
        let candidate = backups_root.join(generation.dir_name());
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ensure_owner_dir(&candidate)?;
                return Ok((generation, candidate));
            }
            Err(source) => {
                return Err(MigrationError::BackupIo {
                    step: BackupStep::Inspect,
                    path: candidate,
                    source,
                });
            }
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
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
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
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            fsx::create_dir_all(dir).map_err(failed(BackupStep::Create))?;
        }
        Err(source) => return Err(failed(BackupStep::Inspect)(source)),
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

/// Relative path inside a pre-migration backup for `source`: its path below
/// the home, or below `state/` for a state directory kept elsewhere.
pub(super) fn backup_relative_path(home: &Home, source: &Path) -> PathBuf {
    if let Ok(relative) = source.strip_prefix(home.root()) {
        return relative.to_path_buf();
    }
    if let Ok(relative) = source.strip_prefix(home.state_dir()) {
        return Path::new("state").join(relative);
    }
    Path::new("state").join(source.file_name().unwrap_or(source.as_os_str()))
}

fn backup_destination(home: &Home, backup_dir: &Path, source: &Path) -> PathBuf {
    backup_dir.join(backup_relative_path(home, source))
}

/// Relative payload layout that `back_up` can emit for `home`, derived from
/// the writer's own machine-configuration paths, state directory mapping,
/// company proposal stores, and workspace envelopes.
pub(super) struct WriterLayout {
    machine_docs: [PathBuf; 3],
    state_root: PathBuf,
    state_db: PathBuf,
}

impl WriterLayout {
    pub(super) fn for_home(home: &Home) -> Self {
        let machine_docs =
            super::_documents::machine_files(home).map(|p| backup_relative_path(home, &p));
        let state_root = home
            .state_dir()
            .strip_prefix(home.root())
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| PathBuf::from("state"));
        let state_db = backup_relative_path(home, &home.state_db_file());
        Self {
            machine_docs,
            state_root,
            state_db,
        }
    }

    pub(super) fn is_state_db(&self, rel: &Path) -> bool {
        rel == self.state_db
    }

    pub(super) fn recognizes_top_dir(&self, name: &str) -> bool {
        let state_top = self
            .state_root
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str());
        state_top == Some(name)
            || name == "companies"
            || name == instrukt_core::home::WORKSPACES_DIR_NAME
    }

    pub(super) fn recognizes_file(&self, rel: &Path) -> bool {
        if self.machine_docs.iter().any(|doc| doc == rel) {
            return true;
        }
        let Some(file_name) = rel.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        if rel.starts_with(&self.state_root) {
            return file_name.ends_with(".db") || file_name.ends_with(".sqlite");
        }
        if rel.starts_with("companies") {
            return file_name.ends_with(".db");
        }
        if rel.starts_with(instrukt_core::home::WORKSPACES_DIR_NAME) {
            return file_name == ".meta.yaml";
        }
        false
    }
}
