//! The upgrade boundary of an existing home
//! (`project/instrukt/spec/feature/runner/module-installation`): every owned
//! SQLite store and machine-owned configuration document an earlier release
//! left behind is backed up, then migrated. `instrukt install` and
//! `instrukt backup restore` into the live home are its only callers; every
//! other command refuses such state and directs to `instrukt install`.
//! Configuration decides how its documents convert
//! ([`config::machine_migration`]); each context declares its stores; this
//! module decides only that the backup precedes every migration.

use std::collections::BTreeSet;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use instrukt_core::config::{self, MachineMigration, PendingDocument};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::state_db::{self, Store, StoreDb, StoreError};
use jiff::Timestamp;

use super::_legacy_review::{self, LegacyReviewFiles};
use super::{InstallationError, Report, Request};

/// A step of writing the pre-migration backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupStep {
    Create,
    Protect,
    Inspect,
    Read,
}

impl std::fmt::Display for BackupStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Create => "create",
            Self::Protect => "protect",
            Self::Inspect => "inspect",
            Self::Read => "read",
        })
    }
}

/// Why a path of the pre-migration backup is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafePath {
    SymbolicLink,
    NotADirectory,
}

impl std::fmt::Display for UnsafePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::SymbolicLink => "path is a symbolic link",
            Self::NotADirectory => "path exists and is not a directory",
        })
    }
}

/// Why the upgrade boundary could not back up or migrate the home.
#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("cannot {step} {} for the pre-migration backup: {source}", path.display())]
    BackupIo {
        step: BackupStep,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("refusing pre-migration backup at {}: {reason}", path.display())]
    UnsafeBackupPath { path: PathBuf, reason: UnsafePath },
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
    Company(#[from] crate::interfaces::CompanyError),
    #[error("cannot remove retired file {}: {source}", path.display())]
    Cleanup {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Configuration(#[from] config::ConfigError),
    #[error(
        "{source}; the pre-migration backup is at {}; completed before the failure: {}",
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

/// Retired runner satellite stores from earlier releases whose files are backed
/// up (for any `.db`) and removed at the upgrade boundary.
const RETIRED_RUNNER_STORES: &[(&str, &str)] = &[
    ("the history extraction-request store", "history-requests"),
    ("the thread-retention store", "thread-retention"),
];

struct RetiredRunnerStore {
    name: &'static str,
    db_path: Option<PathBuf>,
    files: Vec<PathBuf>,
}

/// What an existing home owes before this build can use it.
struct Pending {
    configuration: MachineMigration,
    stores: Vec<(Store, u32, u32)>,
    legacy_review: LegacyReviewFiles,
    retired_runner_stores: Vec<RetiredRunnerStore>,
    legacy_proposal_stores: Vec<crate::interfaces::LegacyProposalStore>,
    /// Stores this build cannot migrate: newer than it knows, or below their
    /// baseline.
    refused: Vec<StoreError>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.configuration.is_empty()
            && self.stores.is_empty()
            && self.legacy_review.is_empty()
            && self.retired_runner_stores.is_empty()
            && self.legacy_proposal_stores.is_empty()
    }
}

/// What the boundary did.
#[derive(Debug, Default)]
pub struct Upgraded {
    /// Whether anything migrated.
    pub migrated: bool,
    /// The backup's location and each completed migration.
    pub notices: Vec<String>,
}

/// Every SQLite store this home owns: the runner's and the ones other
/// contexts declare, deduplicated by file.
fn stores(home: &Home, module_stores: &[Store]) -> Vec<Store> {
    let mut seen = BTreeSet::new();
    [Store::state(home), crate::history::store(home)]
        .into_iter()
        .chain(module_stores.iter().cloned())
        .filter(|store| seen.insert(store.file.clone()))
        .collect()
}

fn inspect_retired_runner_stores(home: &Home) -> Result<Vec<RetiredRunnerStore>, MigrationError> {
    let mut found = Vec::new();
    let state_dir = home.state_dir();
    for &(name, stem) in RETIRED_RUNNER_STORES {
        let db_name = format!("{stem}.db");
        let candidates = [
            db_name.clone(),
            format!("{stem}.db-wal"),
            format!("{stem}.db-shm"),
            format!("{stem}.db-journal"),
            format!("{stem}.lock"),
        ];
        let mut files = Vec::new();
        let mut db_path = None;
        for file_name in candidates {
            let path = state_dir.join(&file_name);
            match std::fs::symlink_metadata(&path) {
                Ok(_) => {
                    state_db::refuse_link(name, &path)?;
                    if file_name == db_name {
                        db_path = Some(path.clone());
                    }
                    files.push(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(MigrationError::BackupIo {
                        step: BackupStep::Inspect,
                        path,
                        source,
                    });
                }
            }
        }
        if !files.is_empty() {
            found.push(RetiredRunnerStore {
                name,
                db_path,
                files,
            });
        }
    }
    Ok(found)
}

/// Inspects every pending migration under `home` without a lock or a copy
/// of a store. With `recover`, as the upgrade boundary inspects, a store
/// holding an interrupted write's rollback journal is first opened through
/// SQLite, which rolls it back; otherwise, as `--check` inspects, it is
/// refused and reported, and nothing is written.
fn inspect(
    home: &Home,
    module_stores: &[Store],
    company: Option<&dyn crate::interfaces::CompanyPorts>,
    recover: bool,
) -> Result<Pending, MigrationError> {
    let configuration = config::machine_migration(home)?;
    let mut pending = Vec::new();
    let mut refused = Vec::new();
    for store in stores(home, module_stores) {
        let found = match store.pending() {
            Err(StoreError::RollbackPending { .. }) if recover => {
                recover_journal(&store)?;
                store.pending()
            }
            found => found,
        };
        match found {
            Ok(Some((found, known))) => pending.push((store, found, known)),
            Ok(None) => {}
            Err(
                error @ (StoreError::Newer { .. }
                | StoreError::Older { .. }
                | StoreError::RollbackPending { .. }),
            ) => {
                refused.push(error);
            }
            Err(error) => return Err(error.into()),
        }
    }
    let legacy_review = LegacyReviewFiles::detect(home)?;
    let retired_runner_stores = inspect_retired_runner_stores(home)?;
    let legacy_proposal_stores = match company {
        Some(company) => company.pending_legacy_proposal_stores(home)?,
        None => Vec::new(),
    };
    Ok(Pending {
        configuration,
        stores: pending,
        legacy_review,
        retired_runner_stores,
        legacy_proposal_stores,
        refused,
    })
}

/// Opens `store` through SQLite, which rolls back the journal an
/// interrupted write left; its version is read again afterwards.
fn recover_journal(store: &Store) -> Result<(), MigrationError> {
    match store.read_as_found(instrukt_core::home::StoreAccess::Live) {
        Ok(_) | Err(StoreError::Newer { .. } | StoreError::Older { .. }) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Records each pending migration as an unmet finding on `report`; nothing is
/// written.
pub(super) fn findings(
    request: &Request<'_>,
    report: &mut Report,
) -> Result<(), InstallationError> {
    let pending = inspect(request.home, &request.module_stores, request.company, false)?;
    for document in pending.configuration.documents() {
        report.finding(
            format!("configuration {}", document.path.display()),
            format!(
                "schema_version {} is older than this build's {}; run `instrukt install` to back it up and migrate it",
                document.from, document.to
            ),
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
    for (name, path) in &pending.legacy_review.dbs {
        report.finding(
            format!("{name} ({})", path.display()),
            "retired review store awaiting consolidation into state/instrukt.db; run `instrukt install` to back it up, import its evidence, and remove it",
        );
    }
    for path in pending
        .legacy_review
        .sidecars
        .iter()
        .chain(pending.legacy_review.locks.iter())
    {
        report.finding(
            format!("legacy review artifact ({})", path.display()),
            "retired review file awaiting cleanup; run `instrukt install` to remove it",
        );
    }
    for retired in &pending.retired_runner_stores {
        let display_path = retired.db_path.as_ref().unwrap_or(&retired.files[0]);
        report.finding(
            format!("{} ({})", retired.name, display_path.display()),
            "retired satellite store left behind by an earlier release; run `instrukt install` to back it up and remove it",
        );
    }
    for legacy in &pending.legacy_proposal_stores {
        let display_path = legacy.db_path.as_ref().unwrap_or(&legacy.legacy_files[0]);
        report.finding(
            format!(
                "company {} knowledge-proposal store ({})",
                legacy.company,
                display_path.display()
            ),
            "legacy SQLite store must be migrated to per-commit JSON files; run `instrukt install` to back it up and migrate it",
        );
    }
    for error in &pending.refused {
        report.finding("store", error);
    }
    Ok(())
}

/// Backs up, then migrates, whatever is pending under `request.home`.
pub(super) fn upgrade(request: &Request<'_>) -> Result<Upgraded, InstallationError> {
    Ok(migrate(
        request.home,
        &request.module_stores,
        request.company,
        request.now,
    )?)
}

/// Backs up, then migrates, what `instrukt backup restore` restored into the
/// live home.
pub(crate) fn migrate_restored(
    home: &Home,
    module_stores: &[Store],
    company: Option<&dyn crate::interfaces::CompanyPorts>,
    now: Timestamp,
) -> Result<Upgraded, MigrationError> {
    migrate(home, module_stores, company, now)
}

/// Retired company satellite SQLite files removed at the upgrade boundary after
/// `state/instrukt.db` commits its migrations (v51 reconciles legacy
/// `connector-read-back.sqlite` watermarks before unlinking).
const RETIRED_COMPANY_SATELLITE_FILES: &[&str] = &[
    "company-replies.db",
    "company-replies.db-wal",
    "company-replies.db-shm",
    "company-replies.db-journal",
    "company-replies.lock",
    "connector-read-back.sqlite",
    "connector-read-back.sqlite-wal",
    "connector-read-back.sqlite-shm",
    "connector-read-back.sqlite-journal",
];

fn migrate(
    home: &Home,
    module_stores: &[Store],
    company: Option<&dyn crate::interfaces::CompanyPorts>,
    now: Timestamp,
) -> Result<Upgraded, MigrationError> {
    let mut pending = inspect(home, module_stores, company, true)?;
    if let Some(error) = pending.refused.pop() {
        return Err(error.into());
    }
    if pending.is_empty() {
        let notices = cleanup_retired_company_satellites(home);
        return Ok(Upgraded {
            migrated: false,
            notices,
        });
    }
    let backup = back_up(home, now, &pending)?;
    let mut notices = vec![format!(
        "pre-migration backup written to {}",
        backup.display()
    )];
    let mut completed = Vec::new();
    if let Err(source) = migrate_each(home, &pending, company, &mut completed) {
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
    notices.extend(completed);
    notices.extend(cleanup_retired_company_satellites(home));
    Ok(Upgraded {
        migrated: true,
        notices,
    })
}

/// Remove retired company satellite files (`company-replies.*` and
/// `connector-read-back.sqlite*`) left behind by earlier releases. Refuses
/// symlinks and directories without failing installation.
fn cleanup_retired_company_satellites(home: &Home) -> Vec<String> {
    let state_dir = home.state_dir();
    let mut notices = Vec::new();
    for name in RETIRED_COMPANY_SATELLITE_FILES {
        let path = state_dir.join(name);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::warn!(
                    event = "retired_company_satellite_skipped",
                    path = %path.display(),
                    reason = %error,
                    "cannot inspect retired company satellite file; leaving it untouched"
                );
                continue;
            }
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            let reason = if meta.file_type().is_symlink() {
                "path is a symbolic link"
            } else {
                "path is not a regular file"
            };
            tracing::warn!(
                event = "retired_company_satellite_skipped",
                path = %path.display(),
                reason,
                "refusing to remove non-regular retired company satellite path"
            );
            continue;
        }
        match fsx::remove_file(&path) {
            Ok(()) => {
                tracing::info!(
                    event = "retired_company_satellite_removed",
                    path = %path.display(),
                    "removed retired company satellite file"
                );
                notices.push(format!(
                    "removed retired company satellite file {}",
                    path.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(
                    event = "retired_company_satellite_skipped",
                    path = %path.display(),
                    reason = %error,
                    "cannot remove retired company satellite file; leaving it untouched"
                );
            }
        }
    }
    notices
}

fn migrate_each(
    home: &Home,
    pending: &Pending,
    company: Option<&dyn crate::interfaces::CompanyPorts>,
    completed: &mut Vec<String>,
) -> Result<(), MigrationError> {
    for (store, found, known) in &pending.stores {
        let migrated = if store.file == home.history_db_file() {
            crate::history::migrate(home).map_err(MigrationError::from)
        } else if store.file == home.state_db_file() && *found < 51 {
            // Strictly after pre-migration backup and before opening state/instrukt.db
            // for v51 migration, pre-read legacy read-back watermarks read-only.
            let legacy_read_back_watermarks = match company {
                Some(company) => company.legacy_read_back_watermarks(home)?,
                None => std::collections::BTreeMap::new(),
            };
            let packet_ref_cb =
                |source: &str, boundary: &str| company.and_then(|c| c.packet_ref(source, boundary));
            let ctx = state_db::StateMigrationContext {
                legacy_read_back_watermarks,
                packet_ref: Some(&packet_ref_cb),
            };
            StoreDb::open_migrating_with(store, &ctx)
                .map(drop)
                .map_err(MigrationError::from)
        } else {
            StoreDb::open_migrating(store)
                .map(drop)
                .map_err(MigrationError::from)
        };
        if let Err(error) = migrated {
            // Each migration commits on its own: report the ones that did.
            match store.stored_schema() {
                Ok(Some(reached)) if reached > *found => {
                    completed.push(migrated_store(store, *found, reached));
                }
                Ok(_) => {}
                Err(unread) => completed.push(format!(
                    "migrated {} ({}) from schema version {found} to a version that could not be read afterwards: {unread}",
                    store.name,
                    store.file.display()
                )),
            }
            return Err(error);
        }
        completed.push(migrated_store(store, *found, *known));
    }
    if !pending.legacy_review.is_empty() {
        completed.push(_legacy_review::consolidate(home, &pending.legacy_review)?);
    }
    if let Some(company_ports) = company {
        for legacy in &pending.legacy_proposal_stores {
            let migrated = company_ports.migrate_legacy_proposal_store(home, &legacy.company)?;
            tracing::info!(
                event = "live_home_migrated",
                target = "knowledge-proposals",
                company = %legacy.company,
                migrated,
                "migrated legacy knowledge-proposals database to per-commit JSON files"
            );
            completed.push(format!(
                "migrated company {} knowledge-proposal store ({migrated} entries) to per-commit JSON files and removed retired files",
                legacy.company
            ));
        }
    }
    for retired in &pending.retired_runner_stores {
        for path in &retired.files {
            state_db::refuse_link(retired.name, path)?;
            match fsx::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(MigrationError::Cleanup {
                        path: path.clone(),
                        source,
                    });
                }
            }
        }
        let display_path = retired.db_path.as_ref().unwrap_or(&retired.files[0]);
        tracing::info!(
            event = "live_home_retired_store_removed",
            target = retired.name,
            files = retired.files.len(),
            "removed retired satellite store files"
        );
        completed.push(format!(
            "removed retired {} ({})",
            retired.name,
            display_path.display()
        ));
    }
    pending
        .configuration
        .apply(home, |document| completed.push(converted(document)))?;
    Ok(())
}

/// Records one store's committed migrations, from `from` to `to`, and
/// renders its notice.
fn migrated_store(store: &Store, from: u32, to: u32) -> String {
    tracing::info!(
        event = "live_home_migrated",
        target = store.name,
        path = %store.file.display(),
        from,
        to,
        "an owned store's migrations committed"
    );
    format!(
        "migrated {} ({}) from schema version {from} to {to}",
        store.name,
        store.file.display()
    )
}

/// Records one converted configuration document and renders its notice.
fn converted(document: &PendingDocument) -> String {
    tracing::info!(
        event = "live_home_migrated",
        target = "configuration",
        path = %document.path.display(),
        from = document.from,
        to = document.to,
        "a machine-owned configuration document moved to this build's schema version"
    );
    let mut text = format!(
        "migrated {} from schema_version {} to {}",
        document.path.display(),
        document.from,
        document.to
    );
    if let Some(notice) = &document.notice {
        text.push_str("; ");
        text.push_str(notice);
    }
    text
}

/// Writes an owner-only (`0700`/`0600`) backup under
/// `<home>/backups/pre-migrate-<time>/`: the machine-owned configuration
/// documents as found, and verified SQLite copies of the state database and
/// every store about to migrate.
fn back_up(home: &Home, now: Timestamp, pending: &Pending) -> Result<PathBuf, MigrationError> {
    let backups_root = home.root().join("backups");
    ensure_owner_dir(&backups_root)?;
    let stamp = now.strftime("%Y%m%dT%H%M%SZ").to_string();
    let backup_dir = allocate_backup_dir(&backups_root, &stamp)?;

    let mut documents = vec![home.global_config()];
    documents.extend(
        pending
            .configuration
            .documents()
            .iter()
            .map(|document| document.path.clone()),
    );
    let mut seen = BTreeSet::new();
    for document in documents
        .into_iter()
        .filter(|path| seen.insert(path.clone()))
    {
        copy_if_present(&document, &backup_destination(home, &backup_dir, &document))?;
    }

    let mut databases = vec![(Store::state(home).name, home.state_db_file())];
    if pending
        .stores
        .iter()
        .any(|(store, found, _)| store.file == home.state_db_file() && *found < 51)
    {
        databases.push((
            "the connector read-back store",
            home.state_dir().join("connector-read-back.sqlite"),
        ));
    }
    databases.extend(
        pending
            .stores
            .iter()
            .map(|(store, _, _)| (store.name, store.file.clone())),
    );
    databases.extend(
        pending
            .legacy_review
            .dbs
            .iter()
            .map(|(name, path)| (*name, path.clone())),
    );
    databases.extend(
        pending
            .retired_runner_stores
            .iter()
            .filter_map(|retired| retired.db_path.clone().map(|path| (retired.name, path))),
    );
    databases.extend(pending.legacy_proposal_stores.iter().filter_map(|legacy| {
        legacy
            .db_path
            .clone()
            .map(|path| ("the knowledge-proposal store", path))
    }));
    let mut seen = BTreeSet::new();
    for (name, source) in databases {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upgrade_boundary_declares_active_stores_and_excludes_retired_satellite_stores() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let files: BTreeSet<_> = stores(&home, &[]).into_iter().map(|s| s.file).collect();
        for f in [home.state_db_file(), home.history_db_file()] {
            assert!(files.contains(&f), "missing {}", f.display());
        }
        for retired in [
            home.state_dir().join("history-requests.db"),
            home.state_dir().join("thread-retention.db"),
        ] {
            assert!(
                !files.contains(&retired),
                "unexpected {}",
                retired.display()
            );
        }
    }

    #[test]
    fn upgrade_removes_retired_company_replies_regular_files_and_skips_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_target = outside.path().join("do-not-delete");
        std::fs::write(&outside_target, b"keep").unwrap();

        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = home.state_dir();
        std::fs::create_dir_all(&state).unwrap();

        let regular_names = [
            "company-replies.db",
            "company-replies.db-wal",
            "company-replies.db-shm",
            "company-replies.lock",
            "connector-read-back.sqlite",
            "connector-read-back.sqlite-wal",
            "connector-read-back.sqlite-shm",
        ];
        for name in regular_names {
            std::fs::write(state.join(name), b"legacy").unwrap();
        }
        let symlink_path = state.join("connector-read-back.sqlite-journal");
        symlink(&outside_target, &symlink_path).unwrap();
        let unrelated = state.join("keep-me.txt");
        std::fs::write(&unrelated, b"unrelated").unwrap();

        // Read-only inspection (`install --check`) reports no pending findings and writes nothing.
        let pending = inspect(&home, &[], None, false).unwrap();
        assert!(pending.is_empty());
        assert!(pending.refused.is_empty());
        for name in regular_names {
            assert!(
                state.join(name).exists(),
                "{name} should remain after inspect"
            );
        }
        assert!(std::fs::symlink_metadata(&symlink_path).is_ok());

        // `migrate` unlinks regular retired files while leaving symlinks and unrelated files untouched.
        let now: Timestamp = "2026-12-05T15:00:00Z".parse().unwrap();
        let upgraded = migrate(&home, &[], None, now).unwrap();
        assert!(!upgraded.migrated);
        assert_eq!(upgraded.notices.len(), regular_names.len());
        for name in regular_names {
            assert!(!state.join(name).exists(), "{name} should be removed");
        }
        assert!(
            std::fs::symlink_metadata(&symlink_path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&outside_target).unwrap(), b"keep");
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"unrelated");
    }

    #[test]
    fn upgrade_boundary_detects_and_migrates_module_stores_under_their_lock() {
        use instrukt_core::state_db::{Migration, Schema, StoreLock};
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();

        let module_db = home.state_dir().join("synthetic-module.db");
        let module_lock = home.state_dir().join("synthetic-module.lock");
        {
            let conn = instrukt_core::state_db::rusqlite::Connection::open(&module_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY); PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        let module_store = Store {
            name: "the synthetic module store",
            file: module_db.clone(),
            lock: StoreLock::Exclusive(module_lock.clone(), Duration::from_secs(5)),
            schema: Schema {
                baseline: Schema::baseline(1),
                create: "CREATE TABLE items (id INTEGER PRIMARY KEY);",
                migrations: &[Migration::Sql(
                    "CREATE TABLE items_v2 (id INTEGER PRIMARY KEY);",
                )],
            },
        };

        let pending = inspect(&home, std::slice::from_ref(&module_store), None, false).unwrap();
        assert_eq!(pending.stores.len(), 1);
        assert_eq!(pending.stores[0].0.file, module_db);
        assert_eq!((pending.stores[0].1, pending.stores[0].2), (1, 2));

        let now: Timestamp = "2026-12-08T08:00:00Z".parse().unwrap();
        let upgraded = migrate(&home, std::slice::from_ref(&module_store), None, now).unwrap();
        assert!(upgraded.migrated);
        assert!(module_lock.exists(), "migration must acquire store's lock");
        let after = module_store.stored_schema().unwrap();
        assert_eq!(after, Some(2));
    }
}
