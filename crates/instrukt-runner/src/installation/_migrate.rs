//! The install/restore upgrade boundary for an existing home
//! (`project/instrukt/spec/feature/runner/module-installation`): every
//! owned SQLite store and machine-owned configuration document an older
//! release left behind is backed up, then migrated. Ordinary commands
//! refuse such state and direct to `instrukt install`; `instrukt install`
//! and `instrukt backup restore` into the live home are the two callers of
//! this module. Configuration decides its documents' conversion order
//! ([`config::machine_migration`]); this module decides only that the
//! backup precedes every conversion.

use std::collections::BTreeSet;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use instrukt_core::config::{self, MachineDocument, MachineMigration, PendingDocument};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::state_db::{self, Store, StoreDb, StoreError};
use jiff::Timestamp;

use super::{InstallationError, Report, Request};

/// Why the upgrade boundary could not back up or migrate the home.
#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("cannot {action} {} for the pre-migration backup: {source}", path.display())]
    BackupIo {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("refusing pre-migration backup at {}: {reason}", path.display())]
    UnsafeBackupPath { path: PathBuf, reason: &'static str },
    #[error("cannot allocate a unique pre-migration backup directory under {}", root.display())]
    BackupName { root: PathBuf },
    #[error("pre-migration backup of {} failed: {source}", path.display())]
    BackupStore {
        path: PathBuf,
        #[source]
        source: Box<StoreError>,
    },
    #[error(transparent)]
    Filesystem(#[from] fsx::FsError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    History(#[from] crate::history::HistoryError),
    #[error(transparent)]
    Configuration(#[from] config::ConfigError),
    #[error(
        "{source}; the pre-migration backup is at {}; migrated before the failure: {}",
        backup.display(),
        if completed.is_empty() { "nothing".to_owned() } else { completed.join(", ") }
    )]
    AfterBackup {
        backup: PathBuf,
        completed: Vec<String>,
        #[source]
        source: Box<MigrationError>,
    },
}

/// What an existing home owes before this build can use it.
struct Pending {
    configuration: MachineMigration,
    stores: Vec<(Store, u32, u32)>,
    newer_stores: Vec<StoreError>,
}

impl Pending {
    fn has_migrations(&self) -> bool {
        !self.configuration.is_empty() || !self.stores.is_empty()
    }
}

/// Every SQLite store owned by this instrukt home: core state, runner stores,
/// and the module stores other contexts declare, deduplicated by file path.
fn collect_stores(home: &Home, module_stores: &[Store]) -> Vec<Store> {
    let mut seen = BTreeSet::new();
    [
        Store::state(home),
        crate::history::store(home),
        crate::requested_review::store(home),
        crate::review::observation_store(home),
        crate::transport::reachability_store(home),
    ]
    .into_iter()
    .chain(module_stores.iter().cloned())
    .filter(|store| seen.insert(store.file.clone()))
    .collect()
}

/// Read-only inspection of every pending configuration and SQLite migration
/// under `home`. Takes no locks, writes nothing and holds no store image.
fn inspect_pending(home: &Home, module_stores: &[Store]) -> Result<Pending, InstallationError> {
    let inspection = home.for_inspection();
    let configuration = config::machine_migration(&inspection)?;
    for skipped in &configuration.uninspected {
        tracing::warn!(
            event = "company_configuration_uninspected",
            company = %skipped.company,
            reason = %skipped.reason,
            "a company's configuration could not be inspected for migration; it is left as found"
        );
    }
    let mut stores = Vec::new();
    let mut newer_stores = Vec::new();
    for store in collect_stores(&inspection, module_stores) {
        match store.needs_migration() {
            Ok(Some((found, known))) => stores.push((store, found, known)),
            Ok(None) => {}
            Err(error @ StoreError::Newer { .. }) => newer_stores.push(error),
            Err(error) => return Err(MigrationError::Store(error).into()),
        }
    }
    Ok(Pending {
        configuration,
        stores,
        newer_stores,
    })
}

/// Inspects pending live-home schema migrations.
///
/// - When `request.check` is true, records every pending migration (and any
///   newer store or uninspectable company) as an unmet finding on `report`
///   without mutating anything.
/// - Otherwise, when at least one migration is owed, writes the pre-migration
///   backup (aborting before any mutation if it fails), then runs every
///   pending configuration and SQLite migration under its own lock, records
///   notices on `report`, and returns `Ok(true)`.
pub(crate) fn run(request: &Request<'_>, report: &mut Report) -> Result<bool, InstallationError> {
    let mut pending = inspect_pending(request.home, &request.module_stores)?;
    for skipped in &pending.configuration.uninspected {
        report.finding(
            format!("company {} configuration", skipped.company),
            format!("cannot be inspected for migration: {}", skipped.reason),
        );
    }
    if request.check {
        for document in &pending.configuration.pending {
            report.finding(
                format!("configuration {}", document.path.display()),
                &document.notice,
            );
        }
        for (store, found, known) in &pending.stores {
            report.finding(
                format!("{} ({})", store.name, store.file.display()),
                format!(
                    "schema version {found} is older than this build's {known}; run `instrukt install` to back it up and migrate it"
                ),
            );
        }
        for error in &pending.newer_stores {
            report.finding("newer store", error);
        }
        return Ok(false);
    }
    if let Some(error) = pending.newer_stores.pop() {
        return Err(MigrationError::Store(error).into());
    }
    if !pending.has_migrations() {
        return Ok(false);
    }
    let backup = take_pre_migration_backup(request.home, request.now, &pending)?;
    report.notices.push(format!(
        "pre-migration backup written to {}",
        backup.display()
    ));
    let completed = apply_pending(request.home, &pending, &backup)?;
    report.notices.extend(completed);
    Ok(true)
}

/// Backs up and migrates older machine-owned configuration and SQLite stores
/// that `instrukt backup restore` restored into the live home. Absent and
/// empty (`user_version == 0`) stores owe nothing.
pub(crate) fn migrate_restored(
    home: &Home,
    module_stores: &[Store],
    now: Timestamp,
) -> Result<(), InstallationError> {
    let mut pending = inspect_pending(home, module_stores)?;
    if let Some(error) = pending.newer_stores.pop() {
        return Err(MigrationError::Store(error).into());
    }
    if !pending.has_migrations() {
        return Ok(());
    }
    let backup = take_pre_migration_backup(home, now, &pending)?;
    apply_pending(home, &pending, &backup)?;
    Ok(())
}

/// Runs every pending migration after the backup at `backup` was written,
/// returning one line per completed migration. A failure carries the backup's
/// location and what completed before it, to the caller and to the log.
fn apply_pending(
    home: &Home,
    pending: &Pending,
    backup: &Path,
) -> Result<Vec<String>, MigrationError> {
    let mut completed = Vec::new();
    let result = migrate_each(home, pending, &mut completed);
    result.map(|()| completed.clone()).map_err(|source| {
        tracing::error!(
            event = "live_home_migration_failed",
            backup = %backup.display(),
            completed = completed.len(),
            error = %source,
            "a live-home migration failed after its pre-migration backup"
        );
        MigrationError::AfterBackup {
            backup: backup.to_path_buf(),
            completed,
            source: Box::new(source),
        }
    })
}

fn migrate_each(
    home: &Home,
    pending: &Pending,
    completed: &mut Vec<String>,
) -> Result<(), MigrationError> {
    pending.configuration.apply(home, |document| {
        completed.push(configuration_migrated(document));
    })?;
    for (store, found, known) in &pending.stores {
        if store.file == home.history_db_file() {
            crate::history::migrate(home)?;
        } else {
            drop(StoreDb::open_migrating(store)?);
        }
        tracing::info!(
            event = "live_home_migrated",
            target = store.name,
            path = %store.file.display(),
            from = *found,
            to = *known,
            "an owned store moved to this build's schema version"
        );
        completed.push(format!(
            "migrated {} ({}) from schema version {found} to {known}",
            store.name,
            store.file.display()
        ));
    }
    Ok(())
}

/// Records one converted configuration document and renders its notice.
fn configuration_migrated(document: &PendingDocument) -> String {
    let (target, company) = match &document.document {
        MachineDocument::Agents(_) => ("agents", None),
        MachineDocument::Global => ("global_config", None),
        MachineDocument::Company(name) => ("company_config", Some(name.as_str())),
    };
    tracing::info!(
        event = "live_home_migrated",
        target,
        company,
        path = %document.path.display(),
        from = document.from,
        to = document.to,
        "a machine-owned configuration document moved to this build's schema version"
    );
    match (document.from, document.to) {
        (_, None) => format!(
            "removed redundant defaults copy {}",
            document.path.display()
        ),
        (Some(from), Some(to)) => format!(
            "migrated {} from schema_version {from} to {to}",
            document.path.display()
        ),
        (None, Some(to)) => format!(
            "migrated {} to schema_version {to}",
            document.path.display()
        ),
    }
}

/// Writes an owner-only (`0700`/`0600`) pre-migration snapshot of present
/// machine-owned configuration files and SQLite databases (always including
/// `state/instrukt.db` when present, plus every migrating store) under
/// `<home>/backups/pre-migrate-<timestamp>/`.
fn take_pre_migration_backup(
    home: &Home,
    now: Timestamp,
    pending: &Pending,
) -> Result<PathBuf, MigrationError> {
    let backups_root = home.root().join("backups");
    ensure_owner_dir(&backups_root)?;

    let stamp = now.strftime("%Y%m%dT%H%M%SZ").to_string();
    let backup_dir = allocate_backup_dir(&backups_root, &stamp)?;

    // Copy present machine-owned configuration files.
    copy_if_present(
        &home.global_config(),
        &backup_dir.join(config::CONFIG_FILE_NAME),
    )?;
    copy_if_present(&home.agents_file(), &backup_dir.join("agents.yaml"))?;
    copy_if_present(
        &home.agents_deployment_file(),
        &backup_dir.join("state/agents-deployment.json"),
    )?;
    for (name, unreadable) in config::company_folders(home)? {
        // A folder that cannot be read is reported as uninspected, and
        // nothing of it migrates; there is nothing to copy.
        if unreadable.is_some() {
            continue;
        }
        let company_dir = home.company_dir(&name);
        let backup_company_dir = backup_dir.join("companies").join(name.as_str());
        copy_if_present(
            &company_dir.join("company.yaml"),
            &backup_company_dir.join("company.yaml"),
        )?;
        copy_if_present(
            &company_dir.join(config::CONFIG_FILE_NAME),
            &backup_company_dir.join(config::CONFIG_FILE_NAME),
        )?;
    }

    // Online-backup `state/instrukt.db` (whenever present) and every migrating SQLite store.
    let mut db_targets: Vec<(&'static str, PathBuf)> = Vec::new();
    let mut seen_dbs = BTreeSet::new();
    let state_store = Store::state(home);
    if path_exists_or_symlink(&state_store.file) && seen_dbs.insert(state_store.file.clone()) {
        db_targets.push((state_store.name, state_store.file));
    }
    for (store, _, _) in &pending.stores {
        if path_exists_or_symlink(&store.file) && seen_dbs.insert(store.file.clone()) {
            db_targets.push((store.name, store.file.clone()));
        }
    }
    for (store_name, src) in db_targets {
        state_db::refuse_link(store_name, &src)?;
        let dest = backup_destination(home, &backup_dir, &src);
        if let Some(parent) = dest.parent() {
            ensure_owner_dir(parent)?;
        }
        let failed = |source| MigrationError::BackupStore {
            path: src.clone(),
            source: Box::new(source),
        };
        state_db::online_backup(&src, &dest).map_err(failed)?;
        state_db::quick_check(&dest).map_err(failed)?;
        fsx::set_permissions(&dest, Permissions::from_mode(0o600)).map_err(|source| {
            MigrationError::BackupIo {
                action: "protect",
                path: dest.clone(),
                source,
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
    let unsafe_path = |reason| MigrationError::UnsafeBackupPath {
        path: dir.to_path_buf(),
        reason,
    };
    let io = |action| {
        move |source| MigrationError::BackupIo {
            action,
            path: dir.to_path_buf(),
            source,
        }
    };
    if let Ok(meta) = std::fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() {
            return Err(unsafe_path("path is a symbolic link"));
        }
        if !meta.is_dir() {
            return Err(unsafe_path("path exists and is not a directory"));
        }
    } else {
        fsx::create_dir_all(dir).map_err(io("create"))?;
    }
    fsx::set_permissions(dir, Permissions::from_mode(0o700)).map_err(io("protect"))
}

fn copy_if_present(src: &Path, dst: &Path) -> Result<(), MigrationError> {
    let io = |action, path: &Path| {
        let path = path.to_path_buf();
        move |source| MigrationError::BackupIo {
            action,
            path,
            source,
        }
    };
    let meta = match std::fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io("inspect", src)(error)),
    };
    if meta.file_type().is_symlink() {
        return Err(MigrationError::UnsafeBackupPath {
            path: src.to_path_buf(),
            reason: "path is a symbolic link",
        });
    }
    if let Some(parent) = dst.parent() {
        ensure_owner_dir(parent)?;
    }
    let bytes = std::fs::read(src).map_err(io("read", src))?;
    Ok(fsx::atomic_write_with_permissions(
        dst,
        &bytes,
        Permissions::from_mode(0o600),
    )?)
}

fn path_exists_or_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn backup_destination(home: &Home, backup_dir: &Path, src: &Path) -> PathBuf {
    if let Ok(rel) = src.strip_prefix(home.root()) {
        return backup_dir.join(rel);
    }
    if let Ok(rel) = src.strip_prefix(home.state_dir()) {
        return backup_dir.join("state").join(rel);
    }
    let name = src
        .file_name()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("store.db"));
    backup_dir.join("state").join(name)
}
